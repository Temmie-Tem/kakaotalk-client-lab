# 카카오랩 단일 세션 구조

**계정과 기기(duuid)가 같으면 한 프로세스만 로그인한다.** 같은 duuid로 두 프로세스를 실행했을 때 먼저 접속한 쪽에서 `loco: session ended by KICKOUT`을 관찰했다. 데몬 실행 중에는 일회성 실험용 `examples/live.rs`를 실행하지 않는다. 두 실행 파일 모두 실제 세션 파일 옆의 `<session>.lock`을 배타적으로 잠근다. 같은 런타임 디렉터리에서는 계정과 기기별 잠금으로 복사본을 통한 중복 실행도 막는다. 실행 중 잠금 파일을 지우지 않는다.

```text
kakaolabctl / TUI(계획) / Node.js 봇
          ↕ Unix 소켓, 한 줄에 JSON 하나
kakaolabd  연결별 IPC 스레드 ↔ 명령 큐와 이벤트 구독
                              ↕
                  단일 Session 소유 스레드 → LOCO / Pilsner
                              ↕
                   <session>.sync.json
```

## 실행과 복구

`loco/`에서 `cargo build --offline --bins`로 빌드한다. 실제 실행은 서버에 접속한다. 본인 계정의 기존 파일 경로를 `KAKAOLAB_SESSION`으로 지정하고 `target/debug/kakaolabd`를 실행한다. 별도 터미널에서 `target/debug/kakaolabctl status` 또는 `target/debug/kakaolabctl watch`로 확인한다. CLI는 세션 파일을 읽지 않는다. 소켓이 여러 개면 `KAKAOLAB_USER_ID`로 선택한다.

- 처음에는 CHECKIN을 거친다. 60초 이상 온라인이던 세션의 통신 오류에는 메모리에 둔 직전 호스트·포트로 한 번 바로 접속해 LOGINLIST(`bg=true`) → GETTOKEN → MCHATLOGS만 보낸다(SETST·GETMETAS·MEMBER·BLSYNC 생략). 두 경로 모두 LOGINLIST 후 기존 커서로 MCHATLOGS 동기화를 수행한다. 로그인 직후와 변경 시 동기화 상태를 0600 파일에 원자적으로 교체한다. 저장에 실패하면 중단한다. 최근 로그와 첨부가 들어 있으므로 외부에 공유하지 않는다.
- `connecting → online → disconnected → backoff → connecting` 순으로 복구한다. 바로 재접속할 수 없거나 재접속 중 통신 오류가 나면 5초부터 두 배씩 늘리고 0~20% 무작위 지연을 더한다. 최대 구간은 250~300초이며 10분 연속 온라인이면 초기화한다. CHANGESVR는 대기 없이 CHECKIN부터 다시 시작한다.
- LOGINLIST부터 다른 송수신과 관계없이 600초마다 PING을 보낸다. 30초 안에 답이 없으면 연결을 끊는다. 데몬은 일반 로그인 때 CHECKIN 연결 전에 설정 → 친구 순으로 조회하고 이후 PING마다 [HTTP 동기화](spec/LOCO.ko.md#101-ping과-상태)를 한다. `KAKAOLAB_HTTP_TICK=0`으로 이 동기화만 끈다. 선택 사항인 zert 조회는 LOGINLIST 뒤에 한다. `bg=true` 재접속 때는 로그인 HTTP 요청을 모두 생략하고, 켜 둔 경우 `/listen` 구독만 다시 연다. 친구 ID는 세션 메모리에만 둔다. HTTP 401은 자동 갱신을 허용한 경우에만 한 번 갱신하고 해당 요청만 한 번 다시 보낸다. 갱신할 수 없는 401이나 429·−336이면 그 세션의 HTTP 주기 요청만 중단한다.
- 일반 로그인은 SETST 1을 보낸다. `bg=true` 재접속에서는 로그인 시 SETST를 생략하고 첫 사용자 요청 직전에 1을 보낸다. 입력할 때 상태가 1이 아니면 ACTION 전에 SETST 1을 보낸다. 발신 직전에도 확인하되 중복 전송하지 않는다. 입력은 발신 횟수에 넣지 않는다. 일반 로그인 또는 마지막 입력·발신 뒤 180초가 지나면 `next_event`에서 2(자리비움)로 바꾼다. 읽음·동기화는 상태를 바꾸지 않는다. 주기적으로 1로 바꾸거나 입력 시각을 무작위로 정해 활동을 꾸며내지 않는다. `Delays.away`가 0이면 일반 로그인 때만 SETST 1을 보낸다.
- SYNCCREATE(새로 만들어지거나 초대된 방)의 `chatRoom`에서 방 종류·최근 로그 위치·활성 멤버·이름(메타 3)·팀채팅 표시(메타 15)를 `SyncState`에 반영한다. GETMETAS와 CHGMETA에서도 이름과 팀채팅 표시를 갱신한다. 방 목록 전용 이벤트는 없으며 `chats`와 `history`로 확인한다.
- KICKOUT은 사유와 관계없이 종료한다. `stopped` 이벤트와 마지막 로그에는 받은 경우에만 `kick_reason`(정수)과 `kick_message`(문자열)를 넣는다. 공식 클라이언트와 서로 재접속하지 않도록 외부에서도 무조건 재시작하지 않는다. 기본 종료 코드는 1이며 `KAKAOLAB_KICKOUT_OK=1`일 때만 0이다. 로그인 오류와 사용자 요청의 서버 제한(-336, HTTP 429 등)도 상태를 알리고 멈춘다.
- **데몬의 자동 갱신은 기본으로 꺼져 있다.** `KAKAOLAB_AUTO_RENEW=1`은 refresh token이 있을 때 LOGINLIST -950이나 위 동기화 요청의 HTTP 401에 한 번 갱신을 허용한다. -950을 만료로 보는 것은 추정이다. 갱신하면 공유 토큰이 바뀌어 공식 클라이언트가 로그아웃된다. HTTP 401이나 다른 상태를 근거로 쓰기 요청을 다시 보내지 않는다.
- 기존 `KAKAOLAB_PROXY`, `KAKAOLAB_PROXY_LOCO`, `KAKAOLAB_CA`, `KAKAOLAB_PILSNER_ZERT`, `KAKAOLAB_PILSNER_LISTEN`, `KAKAOLAB_TRACE`를 지원한다. 프록시는 인증 정보를 볼 수 있으며 추적 파일에는 메시지와 서명된 URL 등이 남을 수 있다.

## IPC 계약

구현 기준은 [연결과 구독](loco/src/bin/kakaolabd/ipc.rs), [명령](loco/src/bin/kakaolabd/commands.rs), [이벤트](loco/src/bin/kakaolabd/events.rs), [세션 실행부](loco/src/bin/kakaolabd.rs)다.

### 연결과 프레임

- Unix 스트림 소켓 경로는 `$XDG_RUNTIME_DIR/kakaolab/<user_id>.sock`이다. 변수가 없거나 비어 있으면 `/tmp/kakaolab-<uid>/<user_id>.sock`을 쓴다. [런타임 디렉터리와 소켓](loco/src/local.rs)은 현재 사용자 소유여야 하며 권한은 각각 0700과 0600이다. 심볼릭 링크는 거부한다. 같은 OS 사용자로 실행한 프로그램은 조회와 발신이 가능하다. [CLI](loco/src/bin/kakaolabctl.rs)는 `KAKAOLAB_USER_ID`가 없으면 유일한 `.sock` 파일을 선택한다.
- UTF-8 JSON 객체 하나에 LF 하나를 붙인다. 읽기 단위와 줄 경계는 다를 수 있다. 요청은 LF 포함 **65,536바이트 이하**다. 초과하거나 LF 없이 끝나면 `id:null`인 `bad_request` 응답 후 연결을 닫는다. 명령 연결의 읽기 제한 시간은 60초, 소켓 쓰기 제한 시간은 2초다.
- 요청의 `id`는 클라이언트가 지정한 u64, `cmd`는 문자열, `args`는 객체다. `args` 생략 시 `{}`를 쓴다. 정의되지 않은 필드는 거부한다. 인자 중 `_id`로 끝나는 값과 `kid`는 양의 i64다. **정수는 따옴표 없는 JSON 숫자**로 전송하고 64비트 정밀도를 유지한다.
- 응답은 같은 `id`와 `ok`를 포함한다. 성공 시 `result`, 실패 시 `error` 객체의 `code`와 `message`(모두 문자열)를 보낸다. JSON이나 요청 ID를 읽을 수 없으면 `id`는 null이다. 한 연결에서 요청을 순서대로 처리한다. 구독에는 전용 연결을 쓴다.

예를 들어 다음 요청에는 아래 두 응답 중 하나가 온다.

```jsonl
{"id":1,"cmd":"history","args":{"chat_id":7,"limit":10}}
{"id":1,"ok":true,"result":[]}
{"id":1,"ok":false,"error":{"code":"offline","message":"session is not online"}}
```

### 명령

표에서 필드의 기본 자료형은 i64다. `str`은 문자열, `bool`은 불리언, `[T]`는 배열, `필드?`는 생략 가능, `T/null`은 값이 null일 수도 있다는 뜻이다. `State`와 `Log` 등은 아래에 정의한 객체다.

| cmd | args | 성공 result |
|---|---|---|
| `status` | `{}` | `State` (현재 상태 이벤트 전체) |
| `subscribe` | `{}` | `{"subscribed":true}` 다음 줄부터 현재 `State`와 후속 이벤트 |
| `chats` | `{}` | `[{chat_id, type:str/null, name:str/null, team?:true, unread:bool, last_log_id, watermark}]` |
| `history` | `{chat_id, limit?:1..100}` | `[Log]` |
| `inspect` | `{chat_id, log_id}` | `Log`에 `type_name:str`, `attachment` 추가 |
| `send` | `{chat_id, text:str}` | `Write` |
| `send_raw` | `{chat_id, type:i32, msg?:str, extra?:object}` | `Write` |
| `reply` | `{chat_id, log_id, text:str}` | `Write` |
| `edit` | `{chat_id, log_id, text:str}` | `{chat_id, log_id, revision:i32}` |
| `delete` | `{chat_id, log_id}` | `{chat_id, log_id}` |
| `forward` | `{chat_id, log_id, to_chat_id}` | `{chat_id, log_id}` (대상 방과 새 로그) |
| `emoticon` | `{chat_id, path:str, text?:str/null}` | `Write` |
| `react` | `{chat_id, log_id, item:str}` | `{chat_id, log_id}` |
| `unreact` | `{chat_id, log_id, item:str}` | `{chat_id, log_id}` |
| `mark_read` | `{chat_id, log_id}` | `{chat_id, log_id}` |
| `open` | `{chat_id}` | `{chat_id}` |
| `set_member_type` | `{chat_id, user_id, member_type:i32}` | `{chat_id, user_id, member_type:i32}` |
| `kick` | `{chat_id, user_id}` | `{chat_id, user_id, kid}` |
| `unkick` | `{chat_id, kid}` | `{chat_id, kid}` |

- `Write`는 `{chat_id, log_id, msg_id, send_at, prev_id}`다. 요청의 `id`와 메시지의 `msg_id`, 로그의 `log_id`를 구분한다.
- `send_raw`(CLI `send-raw <chat_id> '<json>'`)는 `send`와 같은 쓰기 한도를 쓴다. `type`은 삭제 비트(`0x4000`)가 없는 양의 정수, `msg`는 유니코드 스칼라 4,000개 이하, `extra`는 공백 없이 직렬화해 8,192바이트 이하인 JSON 객체다. 본문이 없거나 공백뿐이면 비어 있지 않은 첨부가 필요하다.
- 데몬은 서명된 카드의 재전송을 막기 위해 `extra`의 객체와 배열에서 키가 정확히 `A`, `K`, `ka`인 경우 거부한다. 검증 실패는 `raw_rejected`, 서버 거부는 상태 번호와 응답에 있는 `errMsg`를 전달한다.
- `chats`는 알려진 방을 ID 오름차순으로 반환한다. 모르는 `last_log_id`와 `watermark`는 0이고 `unread`는 `last_log_id > watermark`다. `history`는 방별 최근 200건 캐시에서 최신 `limit`건(기본 20)을 로그 ID 오름차순으로 반환한다.
- `inspect`는 방과 로그 ID가 모두 일치하는 캐시 한 건만 조회한다. 데몬이 실행 중이면 오프라인에서도 시작 시 불러온 캐시 또는 연결이 끊길 때의 캐시를 사용한다. 서버 조회나 읽음 처리는 하지 않는다. 캐시에 없으면 `not_found`다. 통화 신호(51, 52)는 캐시에 저장하지 않는다.
- `inspect`의 `attachment`는 첨부 문자열을 파싱한 JSON 값이다. 객체, 배열, 문자열, 숫자, 불리언, null을 그대로 반환한다. 첨부가 없거나 빈 문자열이면 null, 잘못된 JSON이면 `{"_raw_len":n}`으로 UTF-8 바이트 수만 반환한다. `message`가 있는 로그는 공백과 URL을 포함한 본문을 그대로 반환한다. 가리거나 삭제하지 않은 피드(`kind=0`)의 `message`는 `inspect`에서만 JSON으로 파싱해 반환하며, 파싱에 실패하면 원문 문자열을 반환한다. **로컬 전용**이며 첨부에 서명된 URL과 접근 코드가 포함될 수 있다. 이벤트와 `history`는 기존 표시용 `Log`만 제공한다.
- `type_name`은 0 `feed`, 1 `text`, 2 `photo`, 3 `video`, 4 `contact?`, 5 `audio`, 12·20·25 `emoticon`, 17 `profile`, 18 `file`, 26 `reply`, 27 `multi-photo`, 51·52 `call`, 71 `card`, 72 `alimtalk`, 96 `calendar`, 100 `template card`, 그 외 `unknown`이다. 삭제 비트(`0x4000`)가 있으면 해당 비트를 뺀 유형 이름 앞에 `deleted:`를 붙인다.
- 답장과 전달은 캐시의 원문을 참조한다. `forward`의 출발 방에는 `chat_id` 대신 `from_chat_id`도 허용한다. 수정·삭제는 캐시에 있는 본인 메시지만 가능하다. `emoticon`의 `path`는 보유한 타입 20 이모티콘 경로다. 반응의 `item`은 ASCII 숫자 두 묶음을 밑줄로 구분한다(예: `1_2`). 성공해도 별도 반응 이벤트가 없을 수 있다.
- `mark_read`는 `log_id`를 읽음 위치로 요청한다. `open`은 방을 열고 읽음 처리와 방 유형에 맞는 동기화를 시작한다. 둘 다 쓰기 제한에 포함된다.
- `set_member_type`, `kick`, `unkick`은 오픈채팅 방장 전용이며 모두 쓰기 한도에 포함된다. `user_id`는 해당 방의 멤버 ID다. `member_type`(`mt`)은 2 일반, 4 부방장만 허용한다. 방장 위임(1)은 24시간 재변경 제한 때문에 제공하지 않는다. `kick` 결과의 `kid`로 `unkick`하면 해당 멤버가 재입장할 수 있다.
- 요청 형식 오류는 `bad_request`, 오프라인은 `offline`, 큐 또는 쓰기 한도 초과는 `rate_limited`, 쓰기 후 상태 저장 실패는 `storage`다. 세션 오류는 [Error::code](loco/src/lib.rs)를 따른다(예: `missing_log`, `not_own_message`). `send_photo`, `send_photos`, `send_file`, `send_media`, `send_video`, `send_audio`, `send-photo`, `send-file`, `photo`, `file`, `media`는 모두 `not_supported`다. [업로드 보류 사유](spec/GAPS.ko.md)
- CLI의 `watch`는 `subscribe`에 해당한다. `kakaolabctl inspect <chat_id> <log_id>`는 결과 전체를 마스킹 없이 들여쓴 JSON으로 출력한다. CLI가 제공하는 나머지 명령은 `status`, `chats`, `history`, `send`, `send-raw`, `reply`, `react`, `unreact`, `member-type`, `kick`, `unkick`이다.

### 이벤트

구독 성공 이후에는 요청을 더 보내지 않는다. 각 줄은 `id`와 `ok` 없이 `event` 문자열을 가진 객체다. 아래 표의 `action`도 문자열이며 ‘없음’이면 키를 생략한다. 재구독 시 과거 이벤트를 다시 보내지 않는다. 누락된 메시지는 `history`의 캐시 범위에서만 확인할 수 있다.

| event | action | 그 밖의 필드 |
|---|---|---|
| `state` | 없음 | `user_id, state:str` 및 아래 상태별 필드 |
| `message` | 없음 | `chat_id, log_id, chat_log:Log, no_seen:bool, silence:bool, push_alert:bool/null, author_nickname:str/null, noti_read:bool/null, link_id:i64/null` |
| `message` | `edit` | `chat_id, log_id, feed_log_id, chat_log:Log` |
| `message` | `delete` | `chat_id, log_id, feed_log_id` |
| `message` | `feed` | `chat_id, log_id, feed_type:i32` |
| `reaction` | 없음 | `chat_id, link_id:i64/null, log_id, revision, reactions:[Reaction], mine:[Mine]/null` |
| `typing` | 없음 | `user_id, chat_id, kind:i32, log_id` |
| `read` | 없음 | `chat_id, user_id, watermark, service_id:i64/null, own:bool` |
| `member` | `join`, `leave`, `kick`, `kicked`, `role` | `chat_id, log_id, feed_type:i32, members:[Member]` |
| `openchat` | `link` | `link_id, name:str, description:str/null, host:Member, otk:i32` (방 ID 없음) |
| `openchat` | `staff_only` | `chat_id, log_id, event_type:i32` |
| `openchat` | `voice_room` | `chat_id, revision, meta:Voice` |
| `openchat` | `profile` | `chat_id, link_id, member:Member` |
| `openchat` | `hidden` | `chat_id, log_id, chat_log_infos:[{logId, type:i32}], cover_type:str, hidden:bool` |
| `openchat` | `bots` | `chat_id, bots:[{pid, uid}], author_id, revision` |
| `openchat` | `bot_changed` | `chat_id, log_id, added:bool, bot:{user_id, nick:str}, by:{user_id, nick:str}` |
| `openchat` | `notice` | `chat_id, log_id, web_link:str` |
| `openchat` | `meta` | `chat_id, metas:[{t:i32, revision, summary:str}]` |
| `error` | 없음 | `error:{code:"slow_subscriber", message:"event queue full"}` 전송 시도 후 종료 |

- `State`는 `event:"state"`를 포함한다. `state`가 `connecting`, `online`이면 추가 필드가 없다. `backoff`이면 `delay_ms`(음이 아닌 정수), `disconnected`와 `stopped`이면 `reason:str, code:str, status:정수/null`이 붙는다.
- `Log`의 공통 필드는 `{chat_id, log_id, kind:i32, author_id, send_at, msg_id, prev_id, revision:i32, scope:i32, thread_id:i64/null, hidden:bool, deleted:bool}`이다. `hidden`과 `deleted`가 모두 false이고 `kind`가 0, 51, 52 이외일 때만 `message:str, forwarded:bool`을 추가한다. 이때 답장 원문을 알면 `src_log_id`, 반응 캐시가 있으면 `reactions:{revision, reactions:[Reaction], mine:[Mine]/null}`도 추가한다. 수정·삭제의 `log_id`는 대상이고 `feed_log_id`는 변경 알림 로그다.
- `Reaction`은 `{kind:i32, item:str, count:u64, alt:str/null}`, `Mine`은 `{kind:i32, item:str}`이다. `Member`는 `{userId, nickName:str, mt:i32/null, ptp:i32/null, pli?}`다. 중첩 키의 대소문자에 유의한다.
- `Voice`는 `{liveon:bool, title:str, call_id, start_time, update_time, blind:bool}` 또는 `{count:u64}`다. 원본 첨부, 통화 신호, Pilsner 본문과 미해석 패킷은 이벤트로 내보내지 않는다.

## 제한과 확장

- `status`, `subscribe`, `inspect` 외에는 온라인에서만 처리한다. 연결은 최대 32개, 명령 큐는 8건, 구독 큐는 각 64건이다. 밀린 구독은 가능하면 마지막에 `error` 이벤트로 `slow_subscriber`를 알리고 끊는다.
- 기존 Session 지연과 쓰기 제한(기본 간격 1.5초, 분당 10건)을 유지한다. 데몬은 재접속을 포함해 최근 60초간 쓰기 시도 20건까지 허용한다. `KAKAOLAB_WRITES_PER_MINUTE`로 1~20 사이에서 낮출 수 있다. 초과하거나 명령 큐가 차면 `rate_limited`를 반환한다. 응답을 잃은 쓰기는 전달 여부가 불확실하므로 자동 재전송하지 않는다.
- [Node.js 봇](bot/README.ko.md)은 별도 프로세스로 실행한다. 현재는 본인 계정들만 참여하는 방을 명시적으로 허용해 사용한다. 타인 사칭과 대량 발송은 허용하지 않는다.
