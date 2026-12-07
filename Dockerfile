# 邮件客户端（wormail）开发环境镜像
# 包含：Rust 工具链、OpenSSL 头文件、SQLite（含 CLI 与开发库）、git
FROM rust:1.98-bookworm

ARG DEBIAN_FRONTEND=noninteractive
# 是否顺带安装 cargo-watch 等开发辅助工具（首次构建会多花几分钟）
ARG INSTALL_DEV_TOOLS=0

RUN apt-get update && apt-get install -y --no-install-recommends \
        pkg-config \
        libssl-dev \
        libsqlite3-dev \
        sqlite3 \
        ca-certificates \
        curl \
        git \
        less \
        procps \
        xxd \
    && rm -rf /var/lib/apt/lists/*

ENV CARGO_TERM_COLOR=always \
    RUST_BACKTRACE=1 \
    # 网络抖动容错：失败重试 + 关闭多路复用 + 放宽低速阈值
    CARGO_NET_RETRY=10 \
    CARGO_HTTP_MULTIPLEXING=false \
    CARGO_HTTP_LOW_SPEED_LIMIT=1 \
    CARGO_HTTP_TIMEOUT=120

RUN if [ "$INSTALL_DEV_TOOLS" = "1" ]; then \
        cargo install cargo-watch --locked; \
    fi

# 新建与宿主用户（uid/gid 1000）一致的普通用户，
# 这样 bind mount 到 /work 生成的文件属主不会变成 root。
ARG DEV_UID=1000
ARG DEV_GID=1000
RUN set -eux; \
    if ! getent group "$DEV_GID" >/dev/null; then groupadd -g "$DEV_GID" dev; fi \
    && if ! getent passwd "$DEV_UID" >/dev/null; then \
           useradd -u "$DEV_UID" -g "$DEV_GID" -m -s /bin/bash dev; \
       fi; \
    mkdir -p /usr/local/cargo/registry /usr/local/cargo/git; \
    chown -R "$DEV_UID:$DEV_GID" /usr/local/cargo /usr/local/rustup /home/dev

ENV HOME=/home/dev \
    PATH=/usr/local/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin

# 登录 shell 会重置 PATH，写进 profile 保证交互式终端也能用 cargo/rustc
RUN printf 'export PATH=/usr/local/cargo/bin:$PATH\n' > /etc/profile.d/rust.sh

USER dev
WORKDIR /work

CMD ["sleep", "infinity"]
