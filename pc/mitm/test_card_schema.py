"""Synthetic inputs only. All files (including mitmdump's config) stay in tmp."""
from contextlib import redirect_stdout
import gzip
import io
import json
import os
from pathlib import Path
import shutil
import stat
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from pc.mitm import card_schema as cs

SECRET = "PRIVATE-SECRET-value_NEVER_PRINT"
LONG_ID = 9012345678901234567


def i32(n):
    return struct.pack("<i", n)


def element(value):
    if isinstance(value, tuple):  # Explicit BSON type and payload
        return value
    if value is None:
        return 10, b""
    if isinstance(value, bool):
        return 8, bytes([value])
    if isinstance(value, int):
        if -(1 << 31) <= value < 1 << 31:
            return 16, i32(value)
        return 18, struct.pack("<q", value)
    if isinstance(value, float):
        return 1, struct.pack("<d", value)
    if isinstance(value, str):
        data = value.encode() + b"\0"
        return 2, i32(len(data)) + data
    if isinstance(value, list):
        return 4, bson({str(i): x for i, x in enumerate(value)})
    if isinstance(value, bytes):
        return 5, i32(len(value)) + b"\0" + value
    return 3, bson(value)


def bson(obj):
    body = bytearray()
    for k, v in obj.items():
        tag, data = element(v)
        body.extend(bytes([tag]) + k.encode() + b"\0" + data)
    return i32(len(body) + 5) + body + b"\0"


def frame(obj, method="MSG", status=0):
    body = obj if isinstance(obj, bytes) else bson(obj)
    return struct.pack("<IH11sBI", 42, status, method.encode(), 0, len(body)) + body


def chat(**extra):
    return {"logId": LONG_ID, "type": 71, "message": SECRET, **extra}


def record(chunk, **extra):
    return {"kind": "tcp", "id": SECRET, "from_client": False, "len": len(chunk),
            "hex": chunk.hex(), "t": 1700000000.5, **extra}


class SchemaTests(unittest.TestCase):
    def setUp(self):
        self.c = cs.Catalog()
        self.report = self.c.report

    def assert_private(self, data):
        for value in (SECRET, str(LONG_ID), "https://", "PersonalName",
                      SECRET.encode().hex(), "signatureContents", "sessionValue"):
            self.assertNotIn(value, data)

    def tearDown(self):
        self.assert_private(json.dumps(self.report))

    def test_fragmented_interleaved_and_coalesced(self):
        a = frame({"chatLog": chat()}, status=5)
        b = frame({"message": SECRET, "attachment": SECRET}, "WRITE")
        for part in (a[:1], a[1:18], a[18:40]):
            self.c.tcp("one", False, part)
        self.c.tcp("one", True, b[:15])
        self.c.tcp("two", False, a + a + b)
        self.c.tcp("one", True, b[15:])
        self.c.tcp("one", False, a[40:])
        self.c.finish()
        self.assertEqual(self.c.logs, 3)
        methods = self.report["loco_methods"]
        self.assertEqual(methods["MSG"]["statuses"], {"5": 3})
        self.assertEqual(methods["WRITE"]["directions"], {"client": 1, "server": 1})
        self.assertEqual(methods["MSG"]["body_schema"]["chatLog"], {"chatLog": 3})
        self.assertEqual(methods["WRITE"]["body_schema"]["attachment"], {"attachment": 2})
        self.assertFalse(any(self.c.errors.values()))

    def test_direction_stops_and_cleanup(self):
        good = frame({"chatLog": chat()})
        for i, bad in enumerate((b"M\0SG", b"", b"\xff", b"BAD METHOD")):
            self.c.tcp(i, True, struct.pack("<IH11sBI", 1, 0, bad, 0, 0) + good)
            self.c.tcp(i, True, good)
            self.c.end(i)
        self.c.tcp(5, True, good[:18] + struct.pack("<I", cs.MAX_BODY + 1) + good)
        self.c.tcp(5, True, good)
        self.c.tcp(5, False, good + good[:3])
        self.c.end(5)
        self.assertEqual(self.c.logs, 1)
        self.assertEqual(self.c.errors["reassembly"], 5)
        self.assertEqual(self.c.errors["oversized"], 1)
        self.assertEqual(self.c.buffers, {})

    def test_replay_cap_and_loss_are_directional(self):
        # A full-size chunk is complete when the logger confirms its length.
        base = frame({"message": ""})
        exact = frame({"message": "x" * (65536 - len(base))})
        self.assertEqual(len(exact), 65536)
        self.c.replay_record(record(exact))
        ambiguous = record(exact)
        del ambiguous["len"]
        self.c.replay_record(ambiguous)
        self.c.replay_record(record(frame(chat())))
        self.c.replay_record(record(frame(chat()), from_client=True))
        self.c.finish()
        self.assertEqual(self.c.logs, 1)
        self.assertEqual(self.report["loco_methods"]["MSG"]["count"], 2)
        self.assertEqual(self.c.errors["reassembly"], 1)

    def test_bson_types_and_bounds(self):
        body = dict(a=0.5, b="한글", c={"d": []}, e=[True, False], f=SECRET.encode(),
                    g=(7, b"x"*12), h=(9, b"x"*8), i=None, j=7, k=(17, b"x"*8),
                    l=LONG_ID, m=(19, b"x"*16))
        self.c.tcp(1, False, frame(body))
        schema = self.report["loco_methods"]["MSG"]["body_schema"]
        for path, kind in zip(("a", "b", "c", "c.d", "e", "f", "g", "h", "i", "j", "k", "l", "m"), (
            "float", "str", "obj", "arr", "arr", "binary", "objectid",
            "datetime", "null", "int", "timestamp", "int", "decimal128"
        )):
            self.assertIn(kind, schema[path])
        self.assertEqual(schema["e[]"]["bool"], {"count": 2, "true": 1, "false": 1})
        self.assertEqual(schema["b"]["str"]["min"], 2)
        bad = (b"x", i32(-1) + b"\0", bson({}) + b"x", bson({"a": (8, b"\2")}),
               bson({"a": (2, i32(100))}), bson({"a": (2, i32(1) + b"x")}),
               bson({"a": (5, i32(-1) + b"x")}), bson({"a": (30, b"")}),
               bson({"a": (3, i32(99))}), bson({"a": (4, bson({"notIndex": 1}))}))
        self.c.tcp(1, False, b"".join(map(frame, bad)) + frame({"chatLog": chat()}))
        self.assertEqual(self.c.errors["bson"], len(bad))
        self.assertEqual(self.c.logs, 1)

    def test_nested_templates_and_allowlist(self):
        att = {"P": {"TP": "Feed", "SID": "gift", "FW": False, "SL": {"LPC": "https://" + SECRET},
                     "A": {"version": 2, "signature": "signatureContents"}},
               "C": {"THL": {"TH": [{"W": 4321}, {"W": 1234}]}},
               "TID": 42, "bot": "cb", "ct": {"type": "video"}, "callType": 7,
               "userId": LONG_ID, "SID": SECRET, "title": "PersonalName",
               "P.SID": "sessionValue", "nested": {"P": {"SID": "sessionValue"}},
               "data": {str(LONG_ID): 9, SECRET: False, "PersonalName": True}}
        log = chat(attachment=json.dumps(att), authorId=LONG_ID)
        no_message = dict(log)
        del no_message["message"]
        doc = {"chatDatas": [{"t": "DirectChat", "l": log}, {"t": "OM", "l": [no_message]}],
               "chatRooms": [{"type": "PlusChat"}],
               "nested": [[{"chatLogs": [dict(log, message=""), chat(type=1, attachment="")]}]],
               "type": True, "message": SECRET, "logId": LONG_ID}
        self.c.tcp(1, False, frame(doc, "LOGINLIST"), when=123)
        self.assertEqual(self.report["chat_room_types"], {"DirectChat": 1, "OM": 1, "PlusChat": 1})
        entry = self.report["message_types"]["71"]
        self.assertEqual(entry["count"], 3)
        self.assertEqual(entry["keys_of_chatlog"]["authorId"], 3)
        self.assertEqual(entry["message_kinds"]["absent"], 1)
        self.assertEqual(entry["message_kinds"]["empty"], 1)
        self.assertEqual(entry["message_kinds"]["str"]["min"], 0)
        self.assertEqual(entry["message_kinds"]["str"]["max"], len(SECRET))
        cards = self.report["card_templates"]
        self.assertEqual(len(cards), 1)
        key, card = next(iter(cards.items()))
        self.assertEqual(json.loads(key), [71, "Feed", "gift", 42])
        self.assertEqual(card["count"], 3)
        self.assertTrue(card["has_signature"])
        self.assertEqual(card["first_seen"], 123)
        schema = card["attachment_schema"]
        self.assertEqual(schema, entry["attachment_schema"])
        self.assertEqual(schema["P.SL.LPC"]["str"]["classes"], {"url": 3})
        self.assertEqual(schema["C.THL.TH"]["arr"]["max"], 2)
        self.assertEqual(schema["C.THL.TH[].W"]["int"], {"count": 6})
        self.assertEqual(schema["P.FW"]["bool"]["false"], 3)
        self.assertEqual(schema["P.A.version"]["int"]["values"], {"2": 3})
        self.assertEqual(schema["ct.type"]["str"]["values"], {"video": 3})
        self.assertNotIn("values", schema["nested.P.SID"]["str"])
        body = self.report["loco_methods"]["LOGINLIST"]["body_schema"]
        self.assertNotIn("chatDatas[].l.message", body)
        self.assertNotIn("chatDatas[].l.attachment", body)

    def test_enum_limit_bad_json_and_empty_attachment(self):
        logs = [chat(attachment=json.dumps({"P": {"SID": f"svc{i}"}})) for i in range(55)]
        logs.extend([chat(attachment="{}"), chat(attachment="{"), chat(attachment=""),
                     chat(attachment=json.dumps({"P": {"SID": SECRET, "TID": LONG_ID}}))])
        self.c.tcp(1, False, frame({"chatLogs": logs}, "MCHATLOGS"))
        schema = self.report["message_types"]["71"]["attachment_schema"]
        self.assertEqual(len(schema["P.SID"]["str"]["values"]), 50)
        self.assertNotIn("svc50", json.dumps(self.report))
        self.assertEqual(self.c.errors["json"], 1)

    def test_string_classes(self):
        for kind, value in {"digits": "123456789", "hex": "deadbeef", "text": "안녕하세요",
                            "base64ish": "QUJDREVGR0hJSktM==", "url": "https://example.invalid/",
                            "json": ' {"k":1}'}.items():
            self.assertEqual(cs.string_class(value), kind)

    def test_http_untrusted_metadata_and_bad_json(self):
        url = (f"https://talk-pilsner.kakao.com/users/{SECRET}"
               f"?q={LONG_ID}&{SECRET}=value&userId={LONG_ID}")
        self.c.http("POST", url, 200,
                    ([("content-type", "application/" + SECRET)], b"opaque"),
                    ([("content-type", "application/json")], b"{"))
        http = self.report["http_endpoints"][
            "POST talk-pilsner.kakao.com/users/{id}?q&userId&{key}"]
        self.assertEqual(http["content_types"]["request"], {"{other}": 1})
        self.assertEqual(self.c.errors["json"], 1)
        self.assertEqual(http["response_schema"], {"$size": {"<1024": 1}})

    def test_http_path_query_headers_and_json(self):
        url = (f"https://api.kakao.co.kr/v2/users/{LONG_ID}/photos/PersonalName/"
               f"0123456789abcdef/AbCDefghijklmnop_1234?token={SECRET}&page=1&token=2")
        request = ([("Content-Type", "application/json; charset=utf-8"), ("X-Test", SECRET)],
                   json.dumps({"P": {"SID": "sessionValue"}, "name": "PersonalName"}))
        response = ({"content-type": "application/json", "content-encoding": "gzip"},
                    gzip.compress(json.dumps({"items": [{"id": LONG_ID}]}).encode()))
        self.c.http("POST", url, 200, request, response)
        self.c.http("POST", url.replace("api.kakao.co.kr", "notkakao.com"), 200, request, response)
        self.c.http("POST", url.replace("api.kakao.co.kr", "api.kakao.com.invalid"), 200, request, response)
        self.c.http("POST", url, 404, ([], None),
                    ([("content-type", "image/jpeg; boundary=" + SECRET)], SECRET.encode()))
        endpoints = self.report["http_endpoints"]
        self.assertEqual(len(endpoints), 1)
        http = endpoints["POST api.kakao.co.kr/v2/users/{id}/photos/{id}/{id}/{id}?page&token"]
        self.assertEqual(http["statuses"], {"200": 1, "404": 1})
        self.assertEqual(http["content_types"]["response"]["image/jpeg"], 1)
        self.assertEqual(http["response_schema"]["items[].id"]["int"], {"count": 1})
        self.assertEqual(http["response_schema"]["$size"], {"<1024": 1})
        self.assertNotIn("values", http["request_schema"]["P.SID"]["str"])

    def test_atomic_mode_rate_limit_and_done(self):
        with tempfile.TemporaryDirectory() as directory, redirect_stdout(io.StringIO()) as out:
            path = Path(directory) / "report.json"
            addon = cs.CardSchema(path)
            path.write_text("{}")
            os.chmod(path, 0o644)
            initial = path.stat().st_ino
            with patch.object(cs.time, "monotonic", side_effect=[1, 10, 11, 12]):
                addon.flush()
                self.assertNotEqual(path.stat().st_ino, initial)
                self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)
                addon.catalog.tcp(1, False, frame(chat()))
                addon.flush()
                self.assertFalse(json.loads(path.read_text())["message_types"])
                addon.flush()
                self.assertTrue(json.loads(path.read_text())["message_types"])
                addon.catalog.tcp(1, False, b"x")
                addon.done()
            self.assertEqual(json.loads(path.read_text())["errors"]["reassembly"], 1)
            self.assertEqual(len(out.getvalue().splitlines()), 3)
            self.assert_private(out.getvalue() + path.read_text())
            before = path.read_text()
            with patch.object(cs.os, "replace", side_effect=OSError):
                with self.assertRaises(OSError):
                    cs.atomic_write(path, {})
            self.assertEqual(path.read_text(), before)
            self.assertEqual(list(path.parent.iterdir()), [path])

    def test_mitmdump_synthetic_flows(self):
        from mitmproxy import connection, http, tcp
        from mitmproxy.io import FlowWriter

        binary = Path(sys.executable).with_name("mitmdump")
        client = connection.Client(peername=("127.0.0.1", 1), sockname=("127.0.0.1", 2))
        server = connection.Server(address=("api.kakao.com", 443))
        web = http.HTTPFlow(client, server)
        web.request = http.Request.make("GET", "https://api.kakao.com/user?q=" + SECRET)
        web.response = http.Response.make(200, json.dumps({"name": SECRET}).encode(),
                                          {"Content-Type": "application/json"})
        stream = tcp.TCPFlow(client, server)
        data = frame({"chatLog": chat()})
        stream.messages = [tcp.TCPMessage(False, data[:15]), tcp.TCPMessage(False, data[15:])]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            addon = shutil.copy(cs.__file__, root)
            flows = root / "synthetic.mitm"
            with flows.open("wb") as f:
                writer = FlowWriter(f)
                writer.add(web)
                writer.add(stream)
            run = subprocess.run([binary, "-n", "-q", "--set", f"confdir={root}/config",
                                  "-s", addon, "-r", flows], capture_output=True, text=True,
                                 timeout=20, check=True)
            self.assertEqual(run.stderr, "")
            self.assert_private(run.stdout)
            self.assertTrue(run.stdout.strip())
            for line in run.stdout.splitlines():
                self.assertRegex(line, r"^schema: [0-9]+ logs, [0-9]+ card templates$")
            path, = (root / "captures").glob("schema-*.json")
            self.assert_private(path.read_text())
            report = json.loads(path.read_text())
            self.assertEqual(report["message_types"]["71"]["count"], 1)
            self.assertIn("GET api.kakao.com/user?q", report["http_endpoints"])
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)

    def test_replay_cli(self):
        msg = frame({"chatLog": chat(attachment='{"P":{"TP":"Feed","TID":17}}')})
        lines = [record(msg[:16]), record(msg[16:]),
                 record(b"x" * 65536, len=70000), record(msg), record(msg, from_client=True),
                 {"kind": "tcp_end", "id": SECRET},
                 {"kind": "http", "method": "GET", "url": "https://talk.kakao.com/chat?q=" + SECRET,
                  "request_headers": [], "request_body": json.dumps({"id": LONG_ID}),
                  "status": 200, "response_headers": [["content-type", "application/json"]],
                  "response_body": {"hex": json.dumps({"text": SECRET}).encode().hex()}}]
        with tempfile.TemporaryDirectory() as directory:
            src, dest = Path(directory)/"synthetic.jsonl", Path(directory)/"result.json"
            src.write_text("\n".join(map(json.dumps, lines)))
            run = subprocess.run([sys.executable, cs.__file__, "--replay", src, "--out", dest],
                                 capture_output=True, text=True, check=True)
            self.assertEqual(run.stderr, "")
            self.assertEqual(run.stdout.strip(), "schema: 2 logs, 1 card templates")
            self.assert_private(run.stdout + dest.read_text())
            report = json.loads(dest.read_text())
            self.assertEqual(report["errors"]["reassembly"], 1)
            self.assertEqual(report["message_types"]["71"]["count"], 2)
            self.assertEqual(report["card_templates"]['[71,"Feed",null,17]']["first_seen"], 1700000000)
            http = report["http_endpoints"]["GET talk.kakao.com/chat?q"]
            self.assertIn("text", http["response_schema"])
            self.assertIn("id", http["request_schema"])
            self.assertEqual(stat.S_IMODE(dest.stat().st_mode), 0o600)


if __name__ == "__main__":
    unittest.main()
