"""mitmproxy addon: log Kakao-bound traffic from the lab VM as JSONL.

HTTP: method, URL, status, request/response headers and bodies (bodies capped).
TCP (LOCO): each message as hex, plus a best-effort parse of 22-byte LOCO
headers found at the start of a message.
UDP (e.g. voice): metadata only - size, direction and the first 32 bytes, so
packet formats can be studied without storing call audio. Multicast/DNS skipped.

Output stays local in captures/ (gitignored): it contains account tokens.
"""

import json
import os
import re
import struct
import time

from mitmproxy import http, tcp, udp

OUT = os.path.join(os.path.dirname(__file__), "captures", time.strftime("%Y%m%d-%H%M%S") + ".jsonl")
BODY_CAP = 64 * 1024


def _write(record):
    record["t"] = time.time()
    with open(OUT, "a", encoding="utf-8") as f:
        f.write(json.dumps(record, ensure_ascii=False) + "\n")


def _body(raw):
    if raw is None:
        return None
    raw = raw[:BODY_CAP]
    try:
        return raw.decode("utf-8")
    except UnicodeDecodeError:
        return {"hex": raw.hex()}


# Never store login passwords or My비밀번호 material, in form or JSON bodies.
_SECRET = r"(?:password|hashedPin|pinEncryptedPrivateKey|pinHmac)"


def _request_body(raw):
    body = _body(raw)
    if not isinstance(body, str):
        return body
    body = re.sub(rf"(^|&)({_SECRET}=)[^&]*", r"\1\2<redacted>", body)
    return re.sub(rf'("{_SECRET}"\s*:\s*)"(?:[^"\\]|\\.)*"', r'\1"<redacted>"', body)


def _loco_header(data):
    if len(data) < 22:
        return None
    pid, status = struct.unpack_from("<IH", data, 0)
    method = data[6:17].split(b"\0", 1)[0]
    if not method or any(b > 0x7F or b < 0x20 for b in method):
        return None
    body_type = data[17]
    (body_len,) = struct.unpack_from("<I", data, 18)
    return {"packet_id": pid, "status": status, "method": method.decode(), "body_type": body_type, "body_len": body_len}


def _server(flow):
    conn = flow.server_conn
    return {"address": list(conn.address) if conn.address else None, "sni": conn.sni,
            "tls": conn.tls_established, "tls_version": conn.tls_version}


def response(flow: http.HTTPFlow):
    _write({"kind": "http", "id": flow.id, "server": _server(flow),
            "method": flow.request.method, "url": flow.request.pretty_url,
            "http_version": flow.request.http_version,
            "client_alpn": (flow.client_conn.alpn or b"").decode("ascii", "replace"),
            "client_alpn_offers": [a.decode("ascii", "replace") for a in (flow.client_conn.alpn_offers or [])],
            "request_headers": list(flow.request.headers.items(multi=True)),
            "request_body": _request_body(flow.request.raw_content),
            "status": flow.response.status_code,
            "response_headers": list(flow.response.headers.items(multi=True)),
            "response_body": _body(flow.response.raw_content)})


def error(flow):
    _write({"kind": "error", "id": flow.id, "error": str(flow.error)})


def tcp_start(flow: tcp.TCPFlow):
    _write({"kind": "tcp_start", "id": flow.id, "server": _server(flow)})


def tcp_message(flow: tcp.TCPFlow):
    msg = flow.messages[-1]
    _write({"kind": "tcp", "id": flow.id, "from_client": msg.from_client,
            "len": len(msg.content), "loco": _loco_header(msg.content),
            "hex": msg.content[:BODY_CAP].hex()})


def tcp_end(flow: tcp.TCPFlow):
    _write({"kind": "tcp_end", "id": flow.id})


def tcp_error(flow: tcp.TCPFlow):
    _write({"kind": "tcp_error", "id": flow.id, "error": str(flow.error)})


def tls_failed_client(data):
    _write({"kind": "tls_failed_client", "sni": data.context.client.sni,
            "server": list(data.context.server.address) if data.context.server.address else None,
            "error": str(data.conn.error)})


UDP_HEAD = 32


def _udp_skip(flow):
    addr = flow.server_conn.address
    if not addr:
        return True
    host, port = addr[0], addr[1]
    return port in (53, 5353, 5355, 1900) or host.startswith(("224.", "239.", "255."))


def udp_start(flow: udp.UDPFlow):
    if not _udp_skip(flow):
        _write({"kind": "udp_start", "id": flow.id, "server": list(flow.server_conn.address)})


def udp_message(flow: udp.UDPFlow):
    if _udp_skip(flow):
        return
    msg = flow.messages[-1]
    _write({"kind": "udp", "id": flow.id, "from_client": msg.from_client,
            "len": len(msg.content), "head": msg.content[:UDP_HEAD].hex()})
    # Keep memory bounded on long calls: the flow object need not hold audio.
    flow.messages.clear()


def udp_end(flow: udp.UDPFlow):
    if not _udp_skip(flow):
        _write({"kind": "udp_end", "id": flow.id})
