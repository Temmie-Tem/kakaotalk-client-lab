"""Aggregate LOCO and HTTP schemas in memory. Only report is serializable output."""

import argparse
import json
import os
from pathlib import Path
import re
import struct
import tempfile
import time
from urllib.parse import parse_qsl, urlsplit

HEADER = struct.Struct("<IH11sBI")
MAX_BODY = 32 << 20
REPLAY_CAP = 64 << 10
MAX_DEPTH = 100
LIMIT = 50
OTHER = "{other}"
ENUM_PATHS = frozenset("""
    P.TP P.SID P.VA P.VI P.VW P.VM P.FW P.AD P.KV P.A.version TID P.TID bot
    ct.type callType
""".split())
ROOM_KEYS = {"chatDatas", "chatData", "chatRoom", "chatRooms", "chats", "rooms",
             "room", "chatInfo", "chatInfos", "chatList", "chatRoomList"}

# Keys can themselves be user data (maps indexed by names, URLs or IDs). Only
# export protocol vocabulary and compact card tags. Never concatenate raw keys
# to form an allowlisted path (e.g. a literal key "P.SID").
FIELDS = frozenset("""
    a b c d e f g h i j k l m n o p q r s t u v w x y z
    P TP SID VA VI VW VM FW AD KV A TID C SL LPC LMO LCP ME HD TD TI THL TH
    W H THU BUL BU L SR T D IMT WEB WEBMO WEBPC
    ac activeMemberIds add alt aptp at attach_content attach_only attach_type
    attachment attachments author authorId authorNickname blind bot bots buttons
    byHost ca callId callType category categoryId chatDatas chatData chatId chatIds
    chatInfo chatLog chatLogInfos chatLogs chatName chatRoom chatRooms chatType
    chats children closed_at cmt cmtl cnt co content content_type count coverType
    cs csh csl ct ctMeta cur delay desc dh directChat disabledAutoHide
    disabledStaffAllMention duration ei el emojis emoticonItemPath errMsg errUrl
    errUrlLabel eventType eventUser ex expire extension extra feedType file fpi
    friendsNicknameDuplicable fromChatId fromLogId fullProfileImageUrl guestUrlAccess
    gvr hd height hfac hfacl hh hidden hl id image imageUrls initial invite isOK
    items jsi kid kl lastTokenId lcu len li link linkId linkWritable link_id lip lis
    liu liveon ll lmt ln logId logIds lt lu max mcnt mediaType member members
    mention mentions message messages meta metas mid mids ml mmr modifiedChatLog mr
    msg msgId mt mtl mts myRx name needReady newHost nickName nn noSeen notiRead
    notice objectCode oc ok ol old ols olu omt op opi otk pa params path photo
    photos pi pli prevHost profileImageUrl ptp pv pvs rc rd receiver referer
    resource resourceType revision ri room rooms rsc rscl rt rtl rx sc scope sh
    size sl sound src_linkId src_logId src_message src_type src_userId startTime
    status statusMessage subject sui tag tags targetRevision text threadId
    thumbnailHeight thumbnailHeights thumbnailUrl thumbnailUrls thumbnailWidth
    thumbnailWidths ti title tk tkh token topic type uechk updateTime ur url urlh
    urls userId version vk vt watermark watermarks wh width wl xconVersion
    access_token accessToken account accountId action address array body card cards
    channel chatInfos chatList chatRoomList code createdAt
    data date description displayName email enabled error errors event fields flag
    flags friends header icon index info item key keys label list logs media method
    mobile model nested nick nickname number object options page payload phone
    profile profiles query refresh_token request response result results roomType
    secret sender sentAt signature success summary template templateId time timestamp
    total updatedAt user users value values app appVersion client clientId device
    deviceId emailAddress language locale os osVersion platform resultCode tokenType
    fileName fileSize mimeType display imageUrl preview descriptionUrl deepLink
    button iconUrl webUrl mobileWebUrl caption descriptionText contentType
""".split())


KEY_OK = re.compile(r"[A-Za-z_][A-Za-z0-9_]{0,23}")


def field(key, attachment=False):
    """Keep identifier-shaped field names (discovery is the point); mask keys that look like data:
    digit runs (IDs), long hex, punctuation, non-ASCII text or names over 24 chars."""
    if key in FIELDS:
        return key
    if KEY_OK.fullmatch(key) and not re.search(r"\d{4,}", key) and not re.fullmatch(r"[0-9a-fA-F]{12,}", key):
        return key
    return "{key}"


def names(obj, attachment=False):
    """Field names for one object. If any key looks like data the object is a map (keyed by IDs, names...):
    then every key outside FIELDS is masked too, so name-like keys in the same map never leak."""
    out = {key: field(key, attachment) for key in obj}
    if "{key}" in out.values():
        out = {key: key if key in FIELDS else "{key}" for key in obj}
    return out


# BSON byte-bearing scalars are skipped, never converted to strings or IDs.
class Opaque:
    def __init__(self, kind):
        self.kind = kind


FIXED = {
    0x01: (8, "<d"), 0x07: (12, "objectid"), 0x08: (1, "?"),
    0x09: (8, "datetime"), 0x0A: (0, "null"), 0x10: (4, "<i"),
    0x11: (8, "timestamp"), 0x12: (8, "<q"), 0x13: (16, "decimal128"),
}


def decode_bson(data):
    """Decode exactly one document, bounding each read by its enclosing document."""
    pos = 0

    def take(n, end):
        nonlocal pos
        if n < 0 or pos + n > end:
            raise ValueError
        pos += n
        return pos - n

    def length(end):
        return struct.unpack_from("<i", data, take(4, end))[0]

    def document(limit, depth=0, array=False):
        nonlocal pos
        start = pos
        end = start + length(limit) - 1
        if depth > MAX_DEPTH or not pos <= end < limit or data[end] != 0:
            raise ValueError
        out = [] if array else {}
        while pos < end:
            tag = data[take(1, end)]
            stop = data.index(b"\0", pos, end)
            key = data[pos:stop].decode()
            pos = stop + 1
            if tag in (3, 4):
                value = document(end, depth + 1, tag == 4)
            elif tag == 2:
                n = length(end)
                offset = take(n, end)
                if not n or data[pos - 1] != 0:
                    raise ValueError
                value = data[offset:pos - 1].decode()
            elif tag == 5:
                n = length(end)
                subtype = data[take(1, end)]
                if subtype == 2:
                    if n < 4 or length(end) != n - 4:
                        raise ValueError
                    n -= 4
                take(n, end)
                value = Opaque("binary")
            elif tag in FIXED:
                size, fmt = FIXED[tag]
                offset = take(size, end)
                if fmt == "?" and data[offset] > 1:
                    raise ValueError
                if fmt.startswith(("<", "?")):
                    value = struct.unpack_from(fmt, data, offset)[0]
                else:
                    value = None if tag == 10 else Opaque(fmt)
            else:
                raise ValueError
            if array:
                if key != str(len(out)):
                    raise ValueError
                out.append(value)
            else:
                if key in out:
                    raise ValueError
                out[key] = value
        pos += 1
        return out

    result = document(len(data))
    if pos != len(data):
        raise ValueError
    return result


def string_class(value):
    if re.match(r"[a-zA-Z][a-zA-Z0-9+.-]*://", value):
        return "url"
    if value.isdecimal():
        return "digits"
    if re.fullmatch(r"[a-fA-F0-9]{8,}", value):
        return "hex"
    if re.fullmatch(r"[a-zA-Z0-9_+/-]{12,}={0,2}|[a-zA-Z0-9_+/-]{6,11}={1,2}", value):
        return "base64ish"
    if value.lstrip().startswith(("{", "[")):
        return "json"
    return "text"


def increment(counts, key):
    counts[key] = counts.get(key, 0) + 1


def observe(node, value):
    if isinstance(value, Opaque):
        kind = value.kind
    else:
        kind = {str: "str", int: "int", float: "float", bool: "bool",
                type(None): "null", dict: "obj", list: "arr"}[type(value)]
    stats = node.setdefault(kind, {})
    increment(stats, "count")
    if kind in ("str", "arr"):
        n = len(value)
        stats["min"] = min(n, stats.get("min", n))
        stats["max"] = max(n, stats.get("max", n))
    if kind == "str":
        increment(stats.setdefault("classes", {}), string_class(value))
    if kind == "bool":
        increment(stats, "true" if value else "false")
    return stats


def enum_value(path, value):
    # Even in an enum slot, reject opaque strings, URLs and account-sized IDs.
    if type(value) is int and -(1 << 31) <= value < (1 << 31):
        return value
    if isinstance(value, str) and (
        re.fullmatch(r"[0-9]{1,9}", value)
        or (path in {"P.A.version", "P.VA", "P.VI", "P.VW", "P.VM"}
            and re.fullmatch(r"[0-9]{1,3}(?:\.[0-9]{1,3}){1,3}", value))
        or (re.fullmatch(r"[A-Za-z][A-Za-z0-9_.-]{0,23}", value)
            and string_class(value) == "text")
    ):
        return value
    return None


# HTTP paths may contain names even in very short segments. Keep known route
# words, never arbitrary slugs, percent-encoded data or query values.
ROUTES = frozenset("""
    api win_qt android ios mac pc talk kakao katalk open openchat public private
    account accounts profile profiles user users me my member members friend friends
    search list get set add remove update info sync download upload image images
    file files photo photos media thumbnail thumbs resource resources emoticon
    emoticons sticker stickers item items card cards template templates chat chats
    room rooms chatroom chatrooms message messages messaging log logs link links
    bot bots channel channels settings service services config status data result
    auth login logout oauth token renew_token cert zert by-session prepare
    test endpoint path common batch new latest key keys session sessions
    group groups openlink openlinks emoticonstore poll polls voting calendar
    notice notices drive quota contacts contact thumbnails
""".split())
QUERY = FIELDS | set("""
    q lang locale limit offset cursor next since before after sort order filter
    format fields keyword size count page_size pageSize client app device platform
    appKey app_key api_key accessToken session sessionId signature sig hash ts
    redirect_uri redirect state callback key value param device_uuid uuid email
    search sortBy start end from to target client_id client_secret response_type
    include exclude nextToken channelId chat_id user_id device_id app_version
""".split())
MEDIA = frozenset("""
    application/json application/problem+json application/ld+json application/vnd.api+json
    application/octet-stream application/x-www-form-urlencoded application/xml
    application/protobuf application/x-protobuf application/zip application/pdf
    text/json text/html text/plain text/xml text/css text/javascript multipart/form-data
    image/jpeg image/png image/webp image/gif image/avif image/svg+xml video/mp4
    audio/mpeg audio/mp4 audio/ogg
""".split())


def endpoint(method, url):
    parsed = urlsplit(url)
    host = (parsed.hostname or "").rstrip(".")
    if not host.endswith((".kakao.com", ".kakao.co.kr")):
        return None
    if method not in {"GET", "POST", "PUT", "HEAD", "DELETE", "OPTIONS", "PATCH", "CONNECT", "TRACE"}:
        method = OTHER
    host = ".".join(s if re.fullmatch("[a-z][a-z0-9-]{0,19}", s)
                    and (s in ROUTES or s in {"talk-pilsner", "booking-loco", "ticket-loco"}
                         or string_class(s) == "text") else "{id}" for s in host.split("."))
    parts = []
    for part in (parsed.path or "/").split("/"):
        if not part or part.removesuffix(".json") in ROUTES or re.fullmatch("v[0-9]{1,3}", part):
            parts.append(part)
        else:
            parts.append("{id}")
    keys = {k if k in QUERY else "{key}" for k, _ in parse_qsl(parsed.query, keep_blank_values=True)}
    query = "?" + "&".join(sorted(keys)) if keys else ""
    return f"{method} {host}{'/'.join(parts)}{query}"


def size_bucket(n):
    for bound in (1, 1024, 16384, 65536, 1048576):
        if n < bound:
            return f"<{bound}"
    return ">=1048576"


def is_log(obj):
    return (type(obj.get("type")) is int and "logId" in obj
            and ("attachment" in obj or "message" in obj))


def atomic_write(path, report):
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile("w", encoding="utf-8", dir=path.parent,
                                     delete_on_close=False) as tmp:
        os.fchmod(tmp.fileno(), 0o600)
        json.dump(report, tmp, sort_keys=True, ensure_ascii=True, indent=2)
        tmp.write("\n")
        tmp.close()
        os.replace(tmp.name, path)


class Catalog:
    def __init__(self):
        self.errors = dict.fromkeys(("bson", "json", "reassembly", "oversized"), 0)
        self.report = dict(loco_methods={}, message_types={}, card_templates={},
                           chat_room_types={}, http_endpoints={}, errors=self.errors)
        self.buffers = {}
        self.enums = {}
        self.logs = 0

    def limited(self, path, value):
        # Share the budget between all message types and template groups.
        seen = self.enums.setdefault(path, set())
        if value not in seen and len(seen) >= LIMIT:
            return OTHER
        seen.add(value)
        return value

    def label(self, path, value):
        safe = enum_value(path, value)
        return self.limited(path, safe) if safe is not None else OTHER

    def schema(self, dest, value, path="", attachment=False, depth=0):
        if depth > MAX_DEPTH:
            increment(self.errors, "json")
            return
        stats = observe(dest.setdefault(path or "$", {}), value)
        if attachment and path in ENUM_PATHS and type(value) in (str, int):
            label = self.label(path, value)
            if label != OTHER:
                increment(stats.setdefault("values", {}), str(label))
        if isinstance(value, dict):
            labels = names(value, attachment)
            for key, child in value.items():
                name = labels[key]
                sub = f"{path}.{name}" if path else name
                self.schema(dest, child, sub, attachment, depth + 1)
        elif isinstance(value, list):
            for child in value:
                self.schema(dest, child, path + "[]", attachment, depth + 1)

    def chat_log(self, obj, when):
        self.logs += 1
        kind = self.label("log.type", obj["type"])
        by_type = self.report["message_types"].setdefault(str(kind), {
            "count": 0, "message_kinds": {}, "keys_of_chatlog": {}, "attachment_schema": {},
        })
        increment(by_type, "count")
        for key in obj:
            increment(by_type["keys_of_chatlog"], field(key))
        kinds = by_type["message_kinds"]
        if "message" not in obj:
            increment(kinds, "absent")
        else:
            observe(kinds, obj["message"])
            if obj["message"] == "":
                increment(kinds, "empty")

        raw = obj.get("attachment")
        if raw is None or raw == "":
            return
        try:
            att = json.loads(raw) if isinstance(raw, str) else raw
        except (ValueError, RecursionError):
            increment(self.errors, "json")
            return
        self.schema(by_type["attachment_schema"], att, attachment=True)
        if not isinstance(att, dict):
            return
        props = att.get("P")
        if not isinstance(props, dict):
            if "TID" not in att and kind != 71:
                return
            props = {}
        tid = "TID" if "TID" in att else "P.TID"
        parts = [kind]
        for path, value in (("P.TP", props.get("TP")), ("P.SID", props.get("SID")),
                            (tid, att.get("TID", props.get("TID")))):
            parts.append(None if value is None else self.label(path, value))
        # A JSON tuple key avoids delimiter collisions and preserves numeric types.
        group = json.dumps(parts, separators=(",", ":"))
        card = self.report["card_templates"].setdefault(group, {
            "count": 0, "attachment_schema": {}, "has_signature": False,
            "first_seen": when,
        })
        increment(card, "count")
        card["has_signature"] |= "A" in props
        card["first_seen"] = min(card["first_seen"], when)
        self.schema(card["attachment_schema"], att, attachment=True)

    def walk_loco(self, dest, obj, when, path="", parent=""):
        # Continue detection below a marker without duplicating the subtree.
        if isinstance(obj, dict):
            if is_log(obj):
                self.chat_log(obj, when)
                if dest is not None:
                    increment(dest.setdefault(path or "$", {}), "chatLog")
                dest = None
            elif parent in ROOM_KEYS or "chatId" in obj:
                for key in ("t", "type", "chatType", "roomType"):
                    room = obj.get(key)
                    if isinstance(room, str) and re.fullmatch(r"[A-Z][a-zA-Z]{0,15}Chat|Direct|Multi|O[DM]", room):
                        increment(self.report["chat_room_types"], self.limited("room.type", room))
                        break
        if dest is not None:
            observe(dest.setdefault(path or "$", {}), obj)
        if isinstance(obj, dict):
            labels = names(obj)
            for key, child in obj.items():
                sub = f"{path}.{labels[key]}" if path else labels[key]
                target = dest
                if key in ("chatLog", "attachment") and dest is not None:
                    increment(dest.setdefault(sub, {}), key)
                    target = None
                self.walk_loco(target, child, when, sub, key)
        elif isinstance(obj, list):
            for child in obj:
                self.walk_loco(dest, child, when, path + "[]", parent)

    def frame(self, method, status, client, data, when):
        method = self.limited("method", method)
        entry = self.report["loco_methods"].setdefault(method, {
            "count": 0, "statuses": {}, "directions": {}, "body_schema": {},
        })
        increment(entry, "count")
        increment(entry["statuses"], str(self.limited("loco.status", status)))
        increment(entry["directions"], "client" if client else "server")
        if not data:
            return
        try:
            doc = decode_bson(data)
        except (ValueError, RecursionError, struct.error):
            increment(self.errors, "bson")
            return
        self.walk_loco(entry["body_schema"], doc, when)

    def stop(self, key, reason="reassembly"):
        if key not in self.buffers or self.buffers[key] is not None:
            increment(self.errors, reason)
            self.buffers[key] = None

    def tcp(self, flow_id, client, chunk, when=None):
        key = (flow_id, client)
        buf = self.buffers.setdefault(key, bytearray())
        if buf is None:
            return
        view = memoryview(chunk)
        while view:
            # Append only the bytes required by the current header/body.
            if len(buf) < HEADER.size:
                n = HEADER.size - len(buf)
                buf.extend(view[:n])
                view = view[n:]
                if len(buf) < HEADER.size:
                    return
            _, status, raw, body_type, size = HEADER.unpack_from(buf)
            method = raw.rstrip(b"\0")
            if body_type != 0 or not re.fullmatch(rb"[A-Za-z][A-Za-z0-9_-]{0,10}", method):
                self.stop(key)
                return
            if size > MAX_BODY:
                self.stop(key, "oversized")
                return
            n = HEADER.size + size - len(buf)
            buf.extend(view[:n])
            view = view[n:]
            if len(buf) < HEADER.size + size:
                return
            self.frame(method.decode("ascii"), status, client, buf[HEADER.size:],
                       int(time.time()) if when is None else when)
            buf.clear()

    def end(self, flow_id):
        for client in (False, True):
            if self.buffers.pop((flow_id, client), None):
                increment(self.errors, "reassembly")

    def finish(self):
        for buf in self.buffers.values():
            if buf:
                increment(self.errors, "reassembly")
        self.buffers.clear()

    def http(self, method, url, status, request, response):
        key = endpoint(method, url)
        if key is None:
            return
        entry = self.report["http_endpoints"].setdefault(key, {
            "count": 0, "statuses": {}, "content_types": {},
            "request_schema": {}, "response_schema": {},
        })
        increment(entry, "count")
        code = status if type(status) is int and 100 <= status <= 599 else OTHER
        increment(entry["statuses"], str(self.limited("http.status", code)))
        for side, (headers, raw) in (("request", request), ("response", response)):
            if isinstance(headers, dict):
                headers = headers.items()
            meta = {k.lower(): v.lower().split(";", 1)[0].strip()
                    for k, v in headers if k.lower() in ("content-type", "content-encoding")}
            mime = meta.get("content-type", "")
            is_json = mime.endswith(("/json", "+json"))
            safe = mime if mime in MEDIA else ("application/json" if is_json else OTHER)
            increment(entry["content_types"].setdefault(side, {}), safe if mime else "absent")
            if raw is None:
                continue
            dest = entry[side + "_schema"]
            if isinstance(raw, str):
                raw = raw.encode()
            elif isinstance(raw, dict):
                raw = bytes.fromhex(raw["hex"])
            encoding = meta.get("content-encoding", "")
            try:
                body = raw
                if encoding in ("gzip", "deflate", "br", "zstd") and raw and (is_json or not mime):
                    from mitmproxy.net.encoding import decode
                    body = decode(raw, encoding)
                if body and (is_json or body.lstrip().startswith((b"{", b"["))):
                    self.schema(dest, json.loads(body))
                    continue
            except (ValueError, RecursionError):
                increment(self.errors, "json")
            increment(dest.setdefault("$size", {}), size_bucket(len(raw)))

    def replay_record(self, record):
        kind = record.get("kind")
        if kind == "http":
            self.http(record["method"], record["url"], record["status"],
                      (record.get("request_headers", []), record.get("request_body")),
                      (record.get("response_headers", []), record.get("response_body")))
        elif kind == "tcp":
            key = (record["id"], record["from_client"])
            try:
                raw = bytes.fromhex(record["hex"])
            except (ValueError, TypeError, KeyError):
                self.stop(key)
                return
            original = record.get("len")
            if (original is None and len(raw) >= REPLAY_CAP) or (
                    original is not None and original != len(raw)):
                self.stop(key)
                return
            ts = record.get("t")
            when = int(ts) if type(ts) in (int, float) and 0 < ts < 10**10 else None
            self.tcp(*key, raw, when)
        elif kind in ("tcp_start", "tcp_end", "tcp_error"):
            self.end(record["id"])

    def replay(self, files):
        for path in files:
            with open(path, "rb") as stream:
                for line in stream:
                    try:
                        self.replay_record(json.loads(line))
                    except (ValueError, KeyError, TypeError, AttributeError, RecursionError):
                        increment(self.errors, "json")
        self.finish()

    def save(self, path):
        atomic_write(path, self.report)
        print(f"schema: {self.logs} logs, {len(self.report['card_templates'])} card templates",
              flush=True)


class CardSchema:
    def __init__(self, out=None):
        self.out = out or Path(__file__).parent / "captures" / time.strftime("schema-%Y%m%d-%H%M%S.json")
        self.catalog = Catalog()
        self.last_write = None

    def load(self, loader):
        # WireGuard can log its configuration before the running hook. Start
        # with -q as well, since script loading itself is asynchronous.
        from mitmproxy import ctx
        termlog = ctx.master.addons.get("termlog")
        if termlog:
            termlog.logger.addFilter(lambda record: False)

    def running(self):
        # The built-in dumper prints URLs and TCP data separately from termlog.
        from mitmproxy import ctx
        if hasattr(ctx.options, "flow_detail"):
            ctx.options.flow_detail = 0

    def flush(self, force=False):
        now = time.monotonic()
        if force or self.last_write is None or now - self.last_write >= 10:
            self.last_write = now
            try:
                self.catalog.save(self.out)
            except OSError:
                print("schema: 1 write error", flush=True)

    def tcp_message(self, flow):
        msg = flow.messages[-1]
        self.catalog.tcp(flow.id, msg.from_client, msg.content)
        flow.messages.clear()
        self.flush()

    def tcp_end(self, flow):
        self.catalog.end(flow.id)
        self.flush()

    tcp_error = tcp_end

    def response(self, flow):
        req, res = flow.request, flow.response
        try:
            self.catalog.http(req.method, req.pretty_url, res.status_code,
                              (req.headers.items(multi=True), req.raw_content),
                              (res.headers.items(multi=True), res.raw_content))
        except (ValueError, TypeError, RecursionError):
            increment(self.catalog.errors, "json")
        self.flush()

    def done(self):
        self.catalog.finish()
        self.flush(force=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--replay", nargs="+", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    catalog = Catalog()
    try:
        catalog.replay(args.replay)
        catalog.save(args.out)
    except OSError:
        parser.exit(1, "schema: 1 file error\n")


if __name__ == "__main__":
    main()
else:
    addons = [CardSchema()]
