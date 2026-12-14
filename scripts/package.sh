#!/usr/bin/env bash
# 打包助手：产出一个可以拷到别的电脑直接运行的单文件程序（外加启动说明）。
#
# 用法：
#   ./scripts/package.sh                    # release 构建
#   ./scripts/package.sh --debug            # debug 构建（冒烟测试用，体积大）
#   ./scripts/package.sh --vendored-openssl # Linux 专用：OpenSSL 静态编进去，
#                                           # 目标机不用装 libssl（需要 C 工具链，构建慢）
#
# 产物在 dist/ 下：
#   Linux   wormail-<ver>-linux-<arch>.tar.gz
#   macOS   wormail-<ver>-macos-<arch>.zip（含 .app 包 + 便携版目录）
#   Windows wormail-<ver>-windows-<arch>.zip
set -euo pipefail
cd "$(dirname "$0")/.."

usage() {
	sed -n '3,16p' "$0"
}

profile=release
vendored=0
for arg in "$@"; do
	case "$arg" in
	--debug) profile=debug ;;
	--release) profile=release ;;
	--vendored-openssl) vendored=1 ;;
	-h | --help)
		usage
		exit 0
		;;
	*)
		echo "未知参数：$arg" >&2
		usage
		exit 1
		;;
	esac
done

# 优先读根目录 VERSION（支持四位热修版本如 1.2.7.1），没有则回退 Cargo.toml
if [ -s VERSION ]; then
	version=$(tr -d '[:space:]' < VERSION)
else
	version=$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)
fi
[ -n "$version" ] || {
	echo "无法读取版本号（VERSION / Cargo.toml）" >&2
	exit 1
}

case "$(uname -s)" in
Linux*) target_os=linux ;;
Darwin*) target_os=macos ;;
MINGW* | MSYS* | CYGWIN*) target_os=windows ;;
*)
	echo "不支持的平台：$(uname -s)" >&2
	exit 1
	;;
esac
arch=$(uname -m)
exe=""
[ "$target_os" = windows ] && exe=".exe"

# cargo 的 debug 构建对应 profile 名 dev，产物目录是 debug
if [ "$profile" = release ]; then
	cargo_profile=release
else
	cargo_profile=dev
fi
build_args=("--profile" "$cargo_profile")
if [ "$vendored" = 1 ]; then
	build_args+=(--features vendored-openssl)
fi

echo "==> 构建（$profile，$target_os/$arch）"
cargo build "${build_args[@]}"

bin="target/$profile/wormail$exe"
[ -f "$bin" ] || {
	echo "构建产物不存在：$bin" >&2
	exit 1
}

name="wormail-$version-$target_os-$arch"
dist=dist
pkg="$dist/$name"
rm -rf "$pkg"
mkdir -p "$pkg"

cp "$bin" "$pkg/"
cp README.1.2.0.md "$pkg/README.md"
cp packaging/common/config.example.json "$pkg/"
cp packaging/common/如何运行.txt "$pkg/"

if [ "$target_os" = macos ]; then
	app="$dist/wormail.app"
	rm -rf "$app"
	mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
	cp "$bin" "$app/Contents/MacOS/wormail"
	chmod +x "$app/Contents/MacOS/wormail"
	cp README.1.2.0.md "$app/Contents/Resources/README.md"
	cat >"$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>wormail</string>
  <key>CFBundleDisplayName</key><string>wormail</string>
  <key>CFBundleIdentifier</key><string>local.wormail.app</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleExecutable</key><string>wormail</string>
	<key>LSMinimumSystemVersion</key><string>10.15</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
fi

if [ "$target_os" = linux ]; then
	cat >"$pkg/wormail.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=wormail
Comment=本地优先的多账户邮件客户端
Exec=wormail
Terminal=false
Categories=Network;Email;
DESKTOP
fi

echo "==> 打包"
mkdir -p "$dist"
case "$target_os" in
linux)
	(cd "$dist" && tar -czf "$name.tar.gz" "$name")
	echo "产物：dist/$name.tar.gz"
	;;
macos)
	(cd "$dist" && zip -qr "$name.zip" "wormail.app" "$name")
	echo "产物：dist/$name.zip（含 wormail.app 与便携版目录）"
	;;
windows)
	if command -v powershell >/dev/null 2>&1; then
		powershell -NoProfile -Command \
			"Compress-Archive -Path '$(pwd)/$pkg' -DestinationPath '$(pwd)/dist/$name.zip' -Force"
	elif command -v 7z >/dev/null 2>&1; then
		(cd "$dist" && 7z a -tzip "$name.zip" "$name" >/dev/null)
	else
		echo "需要 powershell 或 7z 才能打包 zip" >&2
		exit 1
	fi
	echo "产物：dist/$name.zip"
	;;
esac

cat <<EOF

完成。目标机器不需要安装 Rust，也不需要设置任何环境变量。

注意：
- Windows / macOS 的 TLS 用系统库（SChannel / Security.framework），无需额外依赖。
- Linux 版默认动态链接系统 OpenSSL：目标机需要有 libssl3（Debian/Ubuntu）或
  openssl-libs（Fedora）。要给不特定发行版使用，用：
    ./scripts/package.sh --vendored-openssl
- 数据目录与配置文件位置见包内「如何运行.txt」。
EOF
