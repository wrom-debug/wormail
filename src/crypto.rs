//! 账户密码加密：AES-256-GCM，密钥存放在数据目录下的 `crypto.key`（0600）。

use std::fs;
use std::path::Path;

use aes_gcm::aead::Aead;
use aes_gcm::aes::cipher::consts::U12;
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use anyhow::{anyhow, bail, Context, Result};

const KEY_FILE: &str = "crypto.key";

pub struct Crypto {
    key: [u8; 32],
}

impl std::fmt::Debug for Crypto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Crypto(<redacted>)")
    }
}

impl Crypto {
    pub fn load_or_create(data_dir: &Path) -> Result<Self> {
        let path = data_dir.join(KEY_FILE);
        let key = if path.exists() {
            let bytes = fs::read(&path).with_context(|| format!("读取密钥 {} 失败", path.display()))?;
            if bytes.len() != 32 {
                bail!("密钥文件长度非法：{}", bytes.len());
            }
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            key
        } else {
            let mut key = [0u8; 32];
            getrandom::fill(&mut key).map_err(|e| anyhow!("生成随机密钥失败: {e}"))?;
            fs::write(&path, key).with_context(|| format!("写入密钥 {} 失败", path.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
            }
            key
        };
        Ok(Self { key })
    }

    fn cipher(&self) -> Result<Aes256Gcm> {
        Aes256Gcm::new_from_slice(&self.key).map_err(|_| anyhow!("无效的 AES 密钥"))
    }

    /// 输出 `v1:<nonce_hex>:<cipher_hex>`
    pub fn encrypt(&self, plaintext: &str) -> Result<String> {
        let cipher = self.cipher()?;
        let mut nonce_bytes = [0u8; 12];
        getrandom::fill(&mut nonce_bytes).map_err(|e| anyhow!("生成 nonce 失败: {e}"))?;
        let nonce = Nonce::<U12>::try_from(&nonce_bytes[..])
            .map_err(|_| anyhow!("nonce 长度非法"))?;
        let ciphertext = cipher
            .encrypt(&nonce, plaintext.as_bytes())
            .map_err(|e| anyhow!("加密失败: {e}"))?;
        Ok(format!("v1:{}:{}", hex_encode(&nonce_bytes), hex_encode(&ciphertext)))
    }

    pub fn decrypt(&self, stored: &str) -> Result<String> {
        let mut parts = stored.split(':');
        let (Some(version), Some(nonce_hex), Some(cipher_hex)) =
            (parts.next(), parts.next(), parts.next())
        else {
            bail!("密文格式非法");
        };
        if version != "v1" {
            bail!("不支持的密文版本: {version}");
        }
        let nonce_bytes = hex_decode(nonce_hex)?;
        if nonce_bytes.len() != 12 {
            bail!("nonce 长度非法");
        }
        let ciphertext = hex_decode(cipher_hex)?;
        let cipher = self.cipher()?;
        let nonce = Nonce::<U12>::try_from(&nonce_bytes[..])
            .map_err(|_| anyhow!("nonce 长度非法"))?;
        let plaintext = cipher
            .decrypt(&nonce, ciphertext.as_slice())
            .map_err(|_| anyhow!("解密失败（密钥不匹配或数据损坏）"))?;
        String::from_utf8(plaintext).context("解密结果不是 UTF-8")
    }
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn hex_decode(s: &str) -> Result<Vec<u8>> {
    if s.len() % 2 != 0 {
        bail!("十六进制长度非法");
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(s.len() / 2);
    for pair in bytes.chunks(2) {
        let hi = (pair[0] as char).to_digit(16).ok_or_else(|| anyhow!("非法十六进制字符"))?;
        let lo = (pair[1] as char).to_digit(16).ok_or_else(|| anyhow!("非法十六进制字符"))?;
        out.push(((hi << 4) | lo) as u8);
    }
    Ok(out)
}

/// 原始字节的 SHA-256 十六进制摘要（用于无 Message-ID 邮件的去重键）。
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    hex_encode(&digest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let crypto = Crypto::load_or_create(dir.path()).unwrap();
        let secret = "我的邮箱授权码 p@ssw0rd";
        let enc = crypto.encrypt(secret).unwrap();
        assert!(enc.starts_with("v1:"));
        assert_ne!(enc, secret);
        assert_eq!(crypto.decrypt(&enc).unwrap(), secret);
        // 重新加载密钥后仍可解密
        let crypto2 = Crypto::load_or_create(dir.path()).unwrap();
        assert_eq!(crypto2.decrypt(&enc).unwrap(), secret);
    }

    #[test]
    fn wrong_key_fails() {
        let dir1 = tempfile::tempdir().unwrap();
        let dir2 = tempfile::tempdir().unwrap();
        let c1 = Crypto::load_or_create(dir1.path()).unwrap();
        let c2 = Crypto::load_or_create(dir2.path()).unwrap();
        let enc = c1.encrypt("secret").unwrap();
        assert!(c2.decrypt(&enc).is_err());
    }

    #[test]
    fn hex_roundtrip() {
        let data = [0u8, 1, 2, 254, 255];
        assert_eq!(hex_decode(&hex_encode(&data)).unwrap(), data);
    }
}
