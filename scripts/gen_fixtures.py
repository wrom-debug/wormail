#!/usr/bin/env python3
"""生成用于手工测试的 .eml 样例文件（含中文 GBK、HTML、附件、无 Message-ID 等）。

用法：python3 scripts/gen_fixtures.py [输出目录，默认 fixtures]
"""

import base64
import os
import sys
from email.message import EmailMessage
from email.utils import formatdate

OUT = sys.argv[1] if len(sys.argv) > 1 else "fixtures"


def write(name: str, data: bytes) -> None:
    path = os.path.join(OUT, name)
    with open(path, "wb") as fh:
        fh.write(data)
    print(f"  {path}  ({len(data)} bytes)")


def simple(subject: str, body: str, message_id: str | None, *, sender="张三 <zhangsan@example.com>") -> bytes:
    lines = [
        f"From: {sender}",
        "To: lisi@example.com, wangwu@example.com",
        "Cc: cc@example.com",
        f"Subject: {subject}",
    ]
    if message_id:
        lines.append(f"Message-ID: <{message_id}>")
    lines += [
        f"Date: {formatdate(localtime=False)}",
        "MIME-Version: 1.0",
        "Content-Type: text/plain; charset=utf-8",
        "Content-Transfer-Encoding: 8bit",
        "",
        body,
        "",
    ]
    return "\r\n".join(lines).encode("utf-8")


def gbk_mail() -> bytes:
    body = "你好，这是一封 GB2312 编码的测试邮件。".encode("gbk")
    head = (
        "From: =?gb2312?B?1cXI/Q==?= <gbk@example.com>\r\n"
        "To: rcpt@example.com\r\n"
        "Subject: =?gb2312?B?xOO6ww==?=\r\n"
        "Message-ID: <fixture-gbk@example.com>\r\n"
        f"Date: {formatdate(localtime=False)}\r\n"
        "MIME-Version: 1.0\r\n"
        "Content-Type: text/plain; charset=gb2312\r\n"
        "Content-Transfer-Encoding: 8bit\r\n\r\n"
    ).encode("ascii")
    return head + body + b"\r\n"


def html_mail() -> bytes:
    msg = EmailMessage()
    msg["From"] = "周报机器人 <bot@example.com>"
    msg["To"] = "team@example.com"
    msg["Subject"] = "HTML 正文邮件"
    msg["Message-ID"] = "<fixture-html@example.com>"
    msg["Date"] = formatdate(localtime=False)
    msg.set_content("这是纯文本备选正文。")
    msg.add_alternative(
        "<html><body><h1>周报</h1><p>本周完成 <b>3</b> 项任务。</p>"
        "<p><a href=\"https://example.com\">详情</a></p></body></html>",
        subtype="html",
    )
    return msg.as_bytes()


def attachment_mail() -> bytes:
    msg = EmailMessage()
    msg["From"] = "文件助手 <files@example.com>"
    msg["To"] = "me@example.com"
    msg["Subject"] = "带附件的邮件（中文文件名）"
    msg["Message-ID"] = "<fixture-att@example.com>"
    msg["Date"] = formatdate(localtime=False)
    msg.set_content("请查收附件。")
    msg.add_attachment(
        "第一行\n第二行\n".encode("utf-8"),
        maintype="text",
        subtype="plain",
        filename="报告说明.txt",
    )
    msg.add_attachment(
        base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFAAH/q842iQAAAABJRU5ErkJggg=="),
        maintype="image",
        subtype="png",
        filename="pixel.png",
    )
    return msg.as_bytes()


def inline_cid_mail() -> bytes:
    png = base64.b64decode(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFAAH/q842iQAAAABJRU5ErkJggg=="
    )
    head = (
        "From: cid@example.com\r\n"
        "To: me@example.com\r\n"
        "Subject: 内联图片（cid）\r\n"
        "Message-ID: <fixture-cid@example.com>\r\n"
        f"Date: {formatdate(localtime=False)}\r\n"
        "MIME-Version: 1.0\r\n"
        'Content-Type: multipart/related; boundary="rel"\r\n\r\n'
        "--rel\r\n"
        "Content-Type: text/html; charset=utf-8\r\n\r\n"
        '<html><body><p>内联图片：</p><img src="cid:pixel@example.com" alt="dot"></body></html>\r\n'
        "--rel\r\n"
        "Content-Type: image/png\r\n"
        "Content-ID: <pixel@example.com>\r\n"
        "Content-Transfer-Encoding: base64\r\n"
        'Content-Disposition: inline; filename="dot.png"\r\n\r\n'
    ).encode("utf-8")
    encoded = base64.b64encode(png) + b"\r\n"
    return head + encoded + b"--rel--\r\n"


def main() -> None:
    os.makedirs(OUT, exist_ok=True)
    print(f"生成样例邮件到 {OUT}/")
    write("01-simple.eml", simple("简单纯文本邮件", "你好，这是第一封测试邮件。\n换行也要保留。", "fixture-simple@example.com"))
    write("02-gbk.eml", gbk_mail())
    write("03-html.eml", html_mail())
    write("04-attachment.eml", attachment_mail())
    write("05-no-message-id.eml", simple("没有 Message-ID 的邮件", "同一个文件导入两次应被 SHA-256 去重。", None))
    write("06-inline-cid.eml", inline_cid_mail())
    # 与 01 完全相同的副本，用于验证去重
    write("07-duplicate-of-01.eml", simple("简单纯文本邮件", "你好，这是第一封测试邮件。\n换行也要保留。", "fixture-simple@example.com"))
    print("完成。")


if __name__ == "__main__":
    main()
