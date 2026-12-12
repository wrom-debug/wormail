#!/usr/bin/env bash
# wormail 容器化开发助手
# 用法：
#   ./dev.sh build          构建/更新镜像
#   ./dev.sh up             启动常驻开发容器
#   ./dev.sh down           停止并删除容器
#   ./dev.sh shell          进入容器 bash
#   ./dev.sh run <cmd...>   在容器内执行命令（如 ./dev.sh run cargo check）
#   ./dev.sh serve          后台启动 server（日志在 data/server.log）
#   ./dev.sh logs           跟踪 server 日志
#   ./dev.sh stop           停止 server
#   ./dev.sh sql            打开容器内的 sqlite3
set -euo pipefail
cd "$(dirname "$0")"

dc() { docker compose "$@"; }

case "${1:-}" in
build)
	dc build
	;;
up)
	dc up -d
	docker exec -it wormail-dev bash -lc 'cargo -V && rustc -V && openssl version && sqlite3 --version'
	;;
down)
	dc down
	;;
shell)
	docker exec -it wormail-dev bash
	;;
run)
	shift
	docker exec -it --workdir /work wormail-dev bash -lc "$*"
	;;
serve)
	docker exec -d wormail-dev bash -lc 'cd /work && WORMAIL_OPEN_BROWSER=0 WORMAIL_DATA=/work/data nohup ./target/debug/wormail >> data/server.log 2>&1 &'
	echo "已启动，访问 http://127.0.0.1:8765"
	;;
logs)
	docker exec -it wormail-dev tail -f data/server.log
	;;
stop)
	docker exec wormail-dev pkill -f target/debug/wormail || true
	echo "已停止"
	;;
sql)
	docker exec -it wormail-dev sqlite3 data/wormail.db
	;;
*)
	sed -n '3,15p' "$0"
	exit 1
	;;
esac
