# Local traffic trace

Set `KAKAOLAB_TRACE=/private/path/photo.trace.jsonl` for the `live` example, or
call `cfg.enable_trace(path)?` before login or renewal. Unset it to disable
tracing. The library reads no environment variables for tracing.

**Never commit or share a trace.** It contains messages, private identifiers,
signed URLs, resources and upload keys. Use a separate path per run. The writer
appends one compact JSON object and a newline per event, then flushes. It creates
files with mode 0600 and rejects existing files with group or other permissions.
Opening errors stop setup. Write errors go to stderr and do not trigger retries.

## Experimental Pilsner startup

Both switches default to off. Set only `KAKAOLAB_PILSNER_ZERT=1` to fetch
`/zert/cert/v1/status/by-session` once after LOGINLIST, or only
`KAKAOLAB_PILSNER_LISTEN=1` to keep `/listen` open alongside prepare. With
both enabled the status GET runs first. No interval timer or reconnect is
scheduled. The CLI prints topic, content type and payload size for events.

The usual `http` records show the requests and the initial /listen response
headers. Match their `connection_id` to prepare and check for distinct
`stream_id` values. Each decoded message adds a `pilsner_frame` record with
`topic`, `content_type` and `payload_len` in bytes. The payload and user ID
are omitted. A `pilsner_end` record describes an observed end or reset.

## Local proxy debugging

In `live`, set `KAKAOLAB_PROXY=127.0.0.1:8080` for regular-mode HTTP CONNECT
on all HTTP traffic, including renewal. Only `127.0.0.1`, `localhost` (IPv4)
and `[::1]` are accepted. Add `KAKAOLAB_PROXY_LOCO=1` to tunnel LOCO as well.
`KAKAOLAB_CA=/path/to/ca.pem` adds PEM roots to WebPKI for **all** TLS,
including direct connections. TLS still verifies the original server name.
Only use a trusted test proxy and CA. The proxy can see unmasked credentials
and messages. Keep its data private and unset these options after testing.

For tunneled events, `remote` is the proxy socket address and `proxied_to`
is the CONNECT destination (`host:port`), which can differ from LOCO SNI.

## JSONL records

Each line has `event`, `direction` (`send` or `recv`, from the client), `ts`
(wall clock) and `mono` (initial wall clock plus elapsed monotonic time).
Both clocks are floating-point Unix seconds. Object key order is immaterial.
These independent examples use synthetic data.

```jsonl
{"body":[["c","i64",123]],"body_hex":"100000001263007b0000000000000000","body_type":0,"direction":"send","event":"loco","method":"SHIP","mono":1700000000.1,"packet_id":6,"status":0,"ts":1700000000.1}
{"alpn":"h2","body":{"len":0,"truncated":false,"utf8":""},"connection_id":1,"direction":"send","event":"http","headers":[[":method","GET"],[":scheme","https"],[":authority","local.test"],[":path","/x"],["authorization","<access:5>-<duuid:6>"]],"host":"local.test","method":"GET","mono":1700000000.2,"path":"/x","protocol":"h2","remote":"127.0.0.1:443","stream_id":1,"tls":"TLSv1_3","ts":1700000000.2}
{"alpn":null,"body":{"len":37,"truncated":false,"utf8":"{\"msg\":\"Not found upload ready key.\"}"},"connection_id":2,"direction":"recv","event":"http","headers":[["Content-Length","37"]],"host":"local.test","method":"POST","mono":1700000000.3,"path":"/up?x=%2F&finalize=true","protocol":"HTTP/1.1","remote":"127.0.0.1:443","status":404,"stream_id":null,"tls":"TLSv1_2","ts":1700000000.3}
{"connection_id":1,"direction":"send","event":"h2_frame","flags":0,"length":6,"mono":1700000000.4,"settings":[[2,0]],"stream_id":0,"ts":1700000000.4,"type":4}
```

### LOCO

`packet_id`, `status`, `method` and `body_type` come from the packet header.
`body` is an ordered array of `[key,type,value]` triples including duplicate
keys. A `doc` repeats this structure. An `array` contains `[type,value]` pairs.
Other tags are `i32`, `i64`, `f64`, `bool`, `str`, `timestamp`, `datetime`, `null`,
`undefined`, `binary`, `objectid` and `decimal128`. Binary values use
`{"subtype":0,"hex":"00ff"}`. Object IDs and decimals use lowercase hex.
Non-finite doubles use strings. Null and undefined both carry JSON null.

String fields named `oauthToken`, `refreshToken`, `accessToken`, `password`,
`token` or `pw` become `<masked:N>` with byte length N. Full device ID values
become `<duuid>`. For unmasked packets `body_hex` is the original body. When
masking applies it is the re-encoded masked BSON, so lengths can change. Empty
bodies have a null tree and empty hex. Undecodable nonempty bodies have both
fields null to prevent credential disclosure.

### HTTP and HTTP/2 frames

Match `http` requests and responses by `connection_id` (process-local) and
`stream_id` (null for HTTP/1.1). `remote` is the connected TCP peer, null for
pipes or opaque streams. `tls` and `alpn` report the negotiated values, with null
for absent ALPN. Both directions carry `host`, `protocol`, `method`, the exact
`path` including query, ordered `headers` pairs and `body`. Requests include
generated fields and HTTP/2 pseudo-headers. Responses carry numeric `status`
separately. Authorization values use `<access:N>-<duuid:M>` with byte lengths.

* Ordinary bodies have original byte `len`, boolean `truncated` and either
  `utf8` or `hex`. Responses retain at most 65,536 bytes before hex encoding,
  stopping at a character boundary for text. Renewal form and JSON credentials
  are masked. Unrecognized renewal bodies use `{"len":N,"masked":true}`.
* Kage multipart bodies use `{"multipart":true,"head":"…","len":N,"file_len":F,"sha1":"…"}`.
  The head ends just before file data. N includes all multipart framing.
  F and the lowercase SHA-1 cover only the file. Unrecognized layouts retain
  only `multipart` and `len`.
* Each `h2_frame` carries numeric wire `type`, `flags`, `stream_id`, payload
  `length` and `connection_id`. Type 4 adds ordered `settings` pairs
  `[identifier,value]` (empty for ACK). Frame payloads are never dumped.
  The HTTP/2 request event describes the intended body when HEADERS are written.
  DATA frame lengths show how much was sent if the peer replies early.
