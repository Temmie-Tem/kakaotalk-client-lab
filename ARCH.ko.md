# 카카오랩 단일 세션 구조

**계정과 기기(duuid)가 같으면 한 프로세스만 로그인한다.** 같은 duuid로 두 프로세스를 실행했을 때 먼저 접속한 쪽에서 `loco: session ended by KICKOUT`을 관찰했다. 데몬 실행 중에는 일회성 실험용 `examples/live.rs`를 실행하지 않는다. 두 실행 파일 모두 실제 세션 파일 옆의 `<session>.lock`을 배타적으로 잠근다. 같은 런타임 디렉터리에서는 계정과 기기별 잠금으로 복사본을 통한 중복 실행도 막는다. 실행 중 잠금 파일을 지우지 않는다.

```text
kakaolabctl / TUI(계획) / 봇 엔진(계획)
          ↕ Unix 소켓, 한 줄에 JSON 하나
kakaolabd  연결별 IPC 스레드 ↔ 명령 큐와 이벤트 구독
                              ↕
                  단일 Session 소유 스레드 → LOCO / Pilsner
                              ↕
                   <session>.sync.json
```

## 실행과 복구

`loco/`에서 `cargo build --offline --bins`로 빌드한다. 실제 실행은 서버에 접속한다. 본인 계정의 기존 파일 경로를 `KAKAOLAB_SESSION`으로 지정하고 `target/debug/kakaolabd`를 실행한다. 별도 터미널에서 `target/debug/kakaolabctl status` 또는 `target/debug/kakaolabctl watch`로 확인한다. CLI는 세션 파일을 읽지 않는다. 소켓이 여러 개면 `KAKAOLAB_USER_ID`로 선택한다.

- 연결할 때마다 CHECKIN과 LOGINLIST를 거쳐 기존 커서로 MCHATLOGS 동기화를 수행한다. 로그인 직후와 변경 시 동기화 상태를 0600 파일에 원자적으로 교체한다. 저장에 실패하면 중단한다. 최근 로그와 첨부가 들어 있으므로 외부에 공유하지 않는다.
- `connecting → online → disconnected → backoff → connecting` 순으로 복구한다. 통신 오류 시 5초부터 두 배씩 늘리고 0~20% 무작위 지연을 더한다. 최대 구간은 250~300초이며 10분 연속 온라인이면 초기화한다. 유휴 600초에 PING을 보내고 30초 안에 답이 없으면 연결을 끊는다. CHANGESVR 한 건에는 대기 없이 한 번 다시 연결한다.
- KICKOUT은 `stopped`와 원인을 알리고 종료한다. 공식 클라이언트와 서로 재접속하지 않도록 외부에서도 무조건 재시작하지 않는다. 기본 종료 코드는 1이며 `KAKAOLAB_KICKOUT_OK=1`일 때만 0이다. 로그인 오류와 서버 제한(-336, HTTP 429 등)도 상태를 알리고 멈춘다.
- **데몬의 자동 갱신은 기본으로 꺼져 있다.** `KAKAOLAB_AUTO_RENEW=1`은 refresh token이 있을 때 기존 LOGINLIST -950 처리에서 한 번 갱신을 허용한다. -950을 만료로 보는 것은 추정이다. 갱신하면 공유 토큰이 바뀌어 공식 클라이언트가 로그아웃된다. HTTP 401이나 다른 상태를 근거로 쓰기 요청을 다시 보내지 않는다.
- 기존 `KAKAOLAB_PROXY`, `KAKAOLAB_PROXY_LOCO`, `KAKAOLAB_CA`, `KAKAOLAB_PILSNER_ZERT`, `KAKAOLAB_PILSNER_LISTEN`, `KAKAOLAB_TRACE`를 지원한다. 프록시는 인증 정보를 볼 수 있으며 추적 파일에는 메시지와 서명된 URL 등이 남을 수 있다.

## 로컬 IPC

`$XDG_RUNTIME_DIR/kakaolab/<user_id>.sock`을 사용한다. 환경 변수가 비어 있으면 `/tmp/kakaolab-<uid>/<user_id>.sock`을 쓴다. 현재 사용자 소유의 디렉터리(0700)와 소켓(0600)만 허용한다. 같은 OS 사용자로 실행한 프로그램은 읽기와 발신 권한을 가진다.

요청은 줄바꿈 포함 최대 64 KiB다. 예를 들어 `{"id":1,"cmd":"history","args":{"chat_id":7,"limit":10}}`에 `{"id":1,"ok":true,"result":[]}` 또는 `{"id":1,"ok":false,"error":{"code":"offline","message":"session is not online"}}`처럼 응답한다. ID는 정수로 보내며 채팅과 로그 ID는 양수다.

| 명령 | 인자와 동작 |
|---|---|
| `status`, `subscribe` | 연결 중에도 상태 조회와 이벤트 구독 가능. 구독 성공 응답 다음 줄부터 현재 상태와 후속 이벤트를 전송 |
| `chats` | 알려진 방의 ID, 유형, 이름, 읽지 않은 로그 유무. 알 수 없는 유형과 이름은 null |
| `history` | `chat_id, limit?`으로 방별 최근 200건 캐시에서 최신 1~100건을 오래된 순으로 반환. 기본 20건 |
| `send`, `reply`, `edit`, `delete` | `chat_id` 필수. send 외에는 `log_id`, delete 외에는 `text` 필요. 수정·삭제는 캐시의 본인 메시지만 허용 |
| `forward`, `emoticon` | 각각 `chat_id, log_id, to_chat_id`와 `chat_id, path, text?`. 기존 글·사진 공유와 보유한 타입 20 이모티콘 지원 |
| `react`, `unreact` | `chat_id, log_id, item`으로 반응 추가·해제 |
| `mark_read`, `open` | 각각 `chat_id, log_id`와 `chat_id`. open은 방을 열고 읽음과 동기화를 시작 |
| 사진·파일 등 신규 미디어 전송 | `not_supported` 반환. [업로드 보류 사유](spec/GAPS.ko.md) 참고 |

CLI는 `status`, `chats`, `history CHAT [N]`, `send CHAT TEXT`, `reply CHAT LOG TEXT`, `react CHAT LOG ITEM`, `unreact CHAT LOG ITEM`, `watch`를 지원한다. watch는 subscribe에 해당한다.

이벤트의 `event`는 `message`(수정·삭제 포함), `reaction`, `typing`, `read`, `member`, `openchat`, `state` 중 하나다. 메시지 본문은 `chat_log.message`에 표시용으로 제공하며 가려진 내용, 통화 신호, 원본 첨부와 미해석 패킷은 제외한다. 구독은 실시간이며 재연결 후 누락분은 history로 확인한다.

## 제한과 확장

- 상태 조회와 구독 외에는 온라인에서만 처리한다. 연결은 최대 32개, 명령 큐는 8건, 구독 큐는 각 64건이다. 밀린 구독은 가능하면 마지막에 `error` 이벤트로 `slow_subscriber`를 알리고 끊는다.
- 기존 Session 지연과 쓰기 제한(기본 간격 1.5초, 분당 10건)을 유지한다. 데몬은 재접속을 포함해 최근 60초간 쓰기 시도 20건까지 허용한다. `KAKAOLAB_WRITES_PER_MINUTE`로 1~20 사이에서 낮출 수 있다. 초과하거나 명령 큐가 차면 `rate_limited`를 반환한다. 응답을 잃은 쓰기는 전달 여부가 불확실하므로 자동 재전송하지 않는다.
- 봇 엔진은 별도 프로세스로 계획한다. 구독기 → 규칙 평가 → 데몬 명령 순으로 처리하고 본인이 관리하는 방에서만 사용한다. 타인 사칭과 대량 발송은 허용하지 않는다.
