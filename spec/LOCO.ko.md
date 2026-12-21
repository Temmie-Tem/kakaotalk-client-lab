# Windows Qt 카카오톡의 LOCO 프로필

## 1. 개요와 범위

[관찰] `loco/vectors/winqt.json`은 2026-12-20에 계정 소유자가 Windows용 카카오톡 26.11.0.552로 로그인한 한 차례의 기록이다. 프로필은 `win_qt`이고 전송한 앱 버전은 `26.11.0`이다. `userId`, `duuid`, `oauthToken`은 길이와 자료형을 유지한 대체값이다.

[관찰] `frames`에는 16개 프레임의 방향·순서·번호·본문 길이가, `methods`에는 방향별 필드와 자료형이 있다. 헤더부터 끝까지 바이트가 있는 자료는 CHECKIN 요청·응답, LOGINLIST 요청, SETST·GETMETAS·BLSYNC 요청이다. HTTP 자료는 `http[0]`에, 연결과 읽기 단위는 `transport`에 있다.

[추정] 이 문서의 적용 범위는 본인 계정의 상호운용성 연구와 오프라인 재현이다. 한 회차의 순서와 값이 모든 기기·세션에 필수인지는 확인하지 못했다. 아래에서 **[관찰]**은 각 절의 관찰 벡터와 계정 소유자가 제공한 공식 PC 앱 관찰 기록, **[문서]**는 각 경로의 비교 자료, **[추정]**은 해석과 구현 선택을 뜻한다. 꺾쇠 안은 대체값이다.

## 2. 프레임 형식

[문서] `sources/mooo/internal/protocol/loco/frame.go`의 헤더는 22바이트이고 다중 바이트 정수는 리틀 엔디언이다. 오프셋은 프레임 시작에서 센다.

| 근거 | 오프셋 | 크기 | 해석 |
|---|---:|---:|---|
| [문서] | 0 | 4 | `packetId` (u32) |
| [문서] | 4 | 2 | 헤더 `status` (u16) |
| [문서] | 6 | 11 | 메서드 이름. NUL 없는 ASCII 1~11바이트 뒤의 남은 자리를 0으로 채운다. |
| [문서] | 17 | 1 | 본문 유형 (u8). BSON은 0이다. |
| [문서] | 18 | 4 | `bodyLen` (u32). 헤더를 제외한 바이트 수다. |
| [문서] | 22 | bodyLen | 본문 |

[관찰] 바이트가 있는 6개 프레임 모두 헤더의 상태와 본문 유형은 0이고 본문 길이는 BSON 문서 길이와 같다. CHECKIN 응답에는 본문에도 `status`가 있다.

[문서] `sources/mooo/internal/protocol/loco/status.go`는 본문의 정수 `status`를 읽어 응답 결과를 판단한다.

[관찰] 클라이언트 요청 번호는 CHECKIN의 1부터 MCHATLOGS의 8까지 이어졌다. 응답이 관찰된 요청은 같은 번호로 돌아왔다. LOGINLIST 응답 직후 서버가 별도 번호 `<push_id>`로 BLSYNC를 보냈다. 나중에 클라이언트가 보낸 BLSYNC의 번호는 7이다.

[추정] 응답은 대기 중인 요청 번호와 대조하고 독립적인 푸시는 별도로 전달한다. 한 번 본 큰 번호로 푸시 전용 범위를 정할 수는 없다.

## 3. 전송 계층

| 근거 | 단계 | TCP 목적지 | TLS 이름(SNI) | TLS 내부 |
|---|---|---|---|---|
| [관찰] | CHECKIN | `ticket-loco.kakao.com:995` | `ticket-loco.kakao.com` | TLS 1.3에서 CHECKIN 한 번을 교환하고 연결 종료 |
| [관찰] | LOCO | 응답의 `host`와 `port` | `kakao.com` | TLS 1.3에서 LOCO 프레임을 바로 전송. SecureV3 추가 계층 없음 |

[관찰] LOCO 연결에서 mitmproxy는 SNI를 기준으로 서버 인증서를 검증했다. 이 회차에는 GETCONF나 booking 연결이 보이지 않았다.

[추정] 두 연결 모두 **인증서 검증을 켠다**. 접속할 주소와 TLS 이름을 따로 보관하고, 신뢰 루트까지의 인증서 체인과 해당 이름을 검증한 뒤에만 프레임을 보낸다. 기본 신뢰 목록은 WebPKI 루트이며 로컬 시험에서는 시험 인증서만 신뢰한다.

[문서] `sources/mooo/internal/client/wire.go`와 `sources/mooo/internal/protocol/loco/secure.go`에서 Mac 경로는 TLS로 경로를 조회한 뒤 세션에 SecureV3를 사용한다. SecureV3는 RSA-OAEP로 키를 전달하고 AES-GCM으로 패킷을 보호한다.

## 4. 스트림 조립과 BSON 규칙

[관찰] 서버의 LOGINLIST 응답과 BLSYNC 푸시가 한 TLS 읽기에 함께 들어왔다. 반대 방향에서는 MEMBER와 GETTOKEN 요청이 한 번에 읽혔다.

[문서] `sources/mooo/internal/protocol/loco/producer.go`는 인증을 마친 바이트를 누적한다. 헤더가 모이면 길이를 확인하고, `22 + bodyLen`바이트가 모일 때마다 한 프레임을 꺼낸다. 남은 바이트는 다음 프레임에 사용한다.

[관찰] 클라이언트 요청 키는 ASCII 바이트 순서다. 예를 들어 `MCCMNC`가 `appVer`보다 먼저 온다. 서버 응답은 이 순서를 따르지 않는다. GETMETAS의 `cs`에는 int64 원소 하나가 있다.

[관찰] CHECKIN 요청의 `userId`는 int32이고 LOGINLIST 응답의 `userId`는 int64다. LOGINLIST 요청에서 `lastTokenId`와 `lbk`는 모두 int32 값 0이다. 응답에서는 각각 int64와 int32다.

[추정] 요청의 `userId`, `lastTokenId`, `lbk`는 부호 있는 32비트 범위에 들어가면 int32, 벗어나면 int64로 인코딩한다. 비어 있던 `chatIds`와 `maxIds`의 원소는 int64로 가정한다. 키 정렬은 요청 문서에만 적용하며 중복 키의 상대 순서와 배열 원소 순서를 보존한다.

## 5. HTTP 계정 API

[관찰] 기준 URL은 `https://katalk.kakao.com/win_qt/`이다. 계정 요청의 `A`는 `win_qt/26.11.0/ko`, `User-Agent`는 `KT/26.11.0 Wd/10.0.26300 ko`, `Accept`는 `*/*`였다. `X-VC`는 소문자 16진수 16자리였고 계정 요청 21건에서 같았다.

[추정] 아래 단계명은 관찰 자료에 붙인 API 이름이다. 벡터는 폼·본문·상태를 요약하며 전체 요청 경로, HTTP 메서드, 재시도 요청의 원문을 제공하지 않는다.

| 근거 | 단계 | 요청과 결과 |
|---|---|---|
| [관찰] | `login.json` | 폼 순서는 `email → password → device_uuid → permanent → os_version → device_name → auto_login → forced`였다. `permanent`는 문자열 true 또는 false, `os_version`은 `10.0.26300`, `device_name`은 Windows 컴퓨터 이름, `auto_login`은 문자열 false였다. 미등록 기기에서 상태는 −100이었다. |
| [관찰] | `passcodeLogin/generate` | 요청은 `device` 안의 `name`, `osVersion`, `uuid`와 최상위 `email`, `password`, `permanent`(불리언 false)를 담았다. 응답 키는 `passcode`(숫자 네 자리), `remainingSeconds`, `status`였다. |
| [관찰] | `passcodeLogin/registerDevice` | 요청은 `device.uuid`, `email`, `password`를 담았다. `nextRequestIntervalInSeconds`에 따라 3초마다 확인했다. 대기 중에는 `status = -100`, 휴대전화에서 승인한 뒤에는 `status = 0`이었다. |

[관찰] 로그인 성공 응답 키는 `userId`, `countryIso`, `countryCode`, `accountId`, `server_time`, `access_token`, `refresh_token`, `token_type`, `autoLoginAccountId`, `displayAccountId`, `mainDeviceAgentName`, `mainDeviceAppVersion`, `recipe`, `bootstrapSettings`, `status`다.

| 근거 | 인증 후 호스트 | 관찰된 헤더 |
|---|---|---|
| [관찰] | `katalk.kakao.com` | `Authorization` = `<154자>`, `Accept-Language` = `ko` |
| [관찰] | `talk-pilsner.kakao.com` | `authorization` = `<154자>`, `talk-agent` = `win_qt/26.11.0`, `talk-language` = `ko` |

[문서] `sources/kakaobridge/docs/protocol-notes.md` §1~2는 REST 인증 값을 `<access_token>-<device_uuid>`로 설명하고 승인 확인 단계에 `passcodeLogin/check`를 기재한다.

[추정] 두 호스트에서 길이가 같다는 사실만으로 값이 서로 같거나 위 조합식을 썼다고 확정할 수 없다. 구형 문서의 승인 확인 경로도 이번 관찰에 그대로 적용하지 않는다.

## 6. CHECKIN

[관찰] 요청 번호는 1이며 본문은 120바이트다. 아래 행은 전송 순서다.

| 근거 | 키 | BSON 형식 | 값 |
|---|---|---|---|
| [관찰] | `MCCMNC` | 문자열 | `999` |
| [관찰] | `appVer` | 문자열 | `26.11.0` |
| [관찰] | `countryISO` | 문자열 | `KR` |
| [관찰] | `lang` | 문자열 | `ko` |
| [관찰] | `ntype` | int32 | 0 |
| [관찰] | `os` | 문자열 | `win_qt` |
| [관찰] | `useSub` | 불리언 | true |
| [관찰] | `userId` | int32 | `<user_id>` |

[관찰] 응답 본문은 294바이트다. 순서대로 `status`(int32, 0), `host`·`host6`(문자열), `port`(int32, 995), `cshost`·`cshost6`(문자열), `csport`(int32), `vsshost`·`vsshost6`(문자열), `vssport`(int32), `cacheExpire`(int32, 600), `MCCMNC`(문자열, `999`)가 왔다. 다음 연결은 `host`와 `port`를 사용했다.

[문서] `sources/mooo/internal/protocol/booking/booking.go`는 `cacheExpire`를 경로 재사용 시간(초)으로 해석한다.

[추정] Windows 클라이언트가 언제 경로를 재사용하고 언제 IPv6 후보를 선택하는지는 이 회차로 알 수 없다.

## 7. LOGINLIST

[관찰] 두 번째 TLS 연결의 첫 요청 번호는 2이고 본문은 367바이트다. 요청 필드와 값은 다음 순서다.

| 근거 | 키 | BSON 형식 | 관찰값 |
|---|---|---|---|
| [관찰] | `MCCMNC` | 문자열 | `999` |
| [관찰] | `appVer` | 문자열 | `26.11.0` |
| [관찰] | `chatIds` | 배열 | 빈 배열 |
| [관찰] | `dtype` | int32 | 2 |
| [관찰] | `duuid` | 문자열 | `<device_uuid>` |
| [관찰] | `lang` | 문자열 | `ko` |
| [관찰] | `lastTokenId` | int32 | 0 |
| [관찰] | `lbk` | int32 | 0 |
| [관찰] | `maxIds` | 배열 | 빈 배열 |
| [관찰] | `ntype` | int32 | 0 |
| [관찰] | `oauthToken` | 문자열 | `<oauth_token>` |
| [관찰] | `os` | 문자열 | `win_qt` |
| [관찰] | `pcst` | int32 | 1 |
| [관찰] | `prtVer` | 문자열 | `1.0` |
| [관찰] | `rp` | 바이너리, 하위 유형 0 | 6바이트 `00 00 ff ff 00 00` |

[추정] `appVer`, `os`, `lang`은 앱 버전·클라이언트 종류·언어를 나타내고 `prtVer`는 프로토콜 버전으로 보인다. `MCCMNC`와 `ntype`은 통신망 관련 값으로 보인다. `duuid`와 `oauthToken`은 각각 기기 식별자와 인증 토큰으로 해석한다. 대체값으로는 HTTP 응답과의 값 일치를 검증할 수 없다.

[문서] `sources/mooo/internal/client/session.go`의 Mac 구현은 기기 UUID와 접근 토큰을 사용하며, 동기화를 재개할 때 `chatIds`·`maxIds`와 `lastTokenId`를 저장한 상태에서 가져온다. `sources/mooo/internal/protocol/sessionlogin/bson.go`는 두 배열의 원소를 int64로 정의한다.

[추정] Windows에서도 두 배열이 채팅별 동기화 위치를 나타내고 `lastTokenId`가 재개 지점일 가능성이 있다. 빈 배열로는 원소 간 대응 관계를 확인할 수 없다.

[관찰] 응답은 3,698바이트다. 필드 순서와 자료형은 다음과 같다.

| 근거 | 순서 | 키와 BSON 형식 |
|---|---|---|
| [관찰] | 1~4 | `status` int32, `userId` int64, `revision` int32, `revisionInfo` 문자열 |
| [관찰] | 5~8 | `rp` 바이너리, `minLogId` int64, `sb` int32, `chatDatas` 배열 |
| [관찰] | 9~12 | `delChatIds` 배열, `kc` 배열, `mcmRevision` int32, `lastTokenId` int64 |
| [관찰] | 13~16 | `lastChatId` int64, `ltk` int32, `lbk` int32, `eof` 불리언 |

## 8. 로그인 후 순서

[관찰] 앞의 CHECKIN 요청·응답과 LOGINLIST 요청·응답에 이어 아래 12개 프레임이 왔다. 길이는 헤더를 뺀 바이트 수다. C는 클라이언트, S는 서버다.

| 근거 | 순서 | 방향 | 번호 | 메서드 | 길이 | 본문 필드 |
|---|---:|---|---|---|---:|---|
| [관찰] | 5 | S→C | `<push_id>` | BLSYNC | 77 | `r` int32, `f` 불리언, `l`·`ts` 배열, `pr` int32, `pf` 불리언, `pl`·`pts` 배열, `status` int32 |
| [관찰] | 6 | C→S | 3 | SETST | 13 | `st` int32 = 1 |
| [관찰] | 7 | S→C | 3 | SETST | 17 | `status` int32 |
| [관찰] | 8 | C→S | 4 | GETMETAS | 25 | `cs` 배열 = [`<id:int64>`] |
| [관찰] | 9 | S→C | 4 | GETMETAS | 245 | `mss` 배열, `status` int32 |
| [관찰] | 10 | C→S | 5 | MEMBER | 44 | `chatId` int64, `memberIds` 배열 |
| [관찰] | 11 | C→S | 6 | GETTOKEN | 63 | `ts` 배열 |
| [관찰] | 12 | S→C | 5 | MEMBER | 552 | `status` int32, `chatId` int64, `members` 배열 |
| [관찰] | 13 | S→C | 6 | GETTOKEN | 161 | `status` int32, `ts`·`os` 배열 |
| [관찰] | 14 | C→S | 7 | BLSYNC | 20 | `pr` int32 = 1, `r` int32 = 1 |
| [관찰] | 15 | C→S | 8 | MCHATLOGS | 68 | `chatIds`·`sinces` 배열 |
| [관찰] | 16 | S→C | 8 | MCHATLOGS | 2887 | `status` int32, `chatLogs` 배열, `eof` 불리언 |

[관찰] MEMBER와 GETTOKEN을 모두 보낸 뒤 두 응답이 순서대로 왔다. 기록이 끝날 때까지 번호 7에 대응하는 BLSYNC 응답은 보이지 않았다.

[추정] 위 순서만으로 BLSYNC가 항상 단방향인지, 다른 요청이 특정 응답을 기다려야 하는지는 결정할 수 없다.

### 8.1 새 기기의 로그인 직후 요청

[관찰] `loco/vectors/winqt_postlogin.json`의 기준 시각은 LOGINLIST 응답을 받은 순간이다. 이 기록에는 DirectChat과 PlusChat이 순서대로 한 개씩 있었다. DirectChat의 `mmr`은 0, PlusChat의 `mmr`은 0이 아닌 int64였다. 두 방 모두 `i` 배열에 사용자 한 명이 있었다.

| 근거 | 번호 | 경과 시간 | 메서드 | 본문과 전송 단위 |
|---|---:|---:|---|---|
| [관찰] | 3 | 509 ms | SETST | `st` int32 = 1 |
| [관찰] | 4 | 532 ms | GETMETAS | `cs` 배열에 PlusChat의 int64 ID 한 개 |
| [관찰] | 5 | 543 ms | MEMBER | `chatId` int64, `memberIds` 배열에 PlusChat의 int32 멤버 ID 한 개 |
| [관찰] | 6 | 543 ms | GETTOKEN | `ts` int32 배열 [3, 4, 10, 9, 11, 12, 18]. MEMBER 바로 뒤에 같은 TLS 쓰기로 전송 |
| [관찰] | 7 | 749 ms | BLSYNC | `pr`과 `r`은 각각 int32 값 1 |
| [관찰] | 8 | 841 ms | MCHATLOGS | `chatIds`에 LOGINLIST 순서대로 두 int64 ID, `sinces`에 각각 int32 값 0 |

[추정] 구현은 이 시각들을 설정 가능한 목표로 사용한다. 앞선 응답이 늦으면 해당 응답을 받은 뒤 다음 요청을 보낸다. 고정된 서버 요구 시간인지 확인되지 않았다. BLSYNC는 응답을 기다리지 않고 다음 단계로 넘어가며 같은 번호로 뒤늦게 돌아온 응답은 검사한다. MEMBER와 GETTOKEN은 두 응답의 순서와 관계없이 번호를 대조한다.

[추정] GETMETAS는 `chatData.c`별로 받은 `mmr`이 로그인 전 저장값과 다른 방을 고른다. 저장값이 없으면 0으로 본다. `mmr`이 없으면 기존 값을 유지한다. Rust는 이전 버전에서 0보다 큰 리비전만 저장하고 메타를 읽지 않은 방도 일반 로그인 때 한 번 더 조회한다. 이름이 없는 방도 메타 배열을 읽었으면 같은 리비전에서 다시 조회하지 않는다. MEMBER는 전체 DirectChat의 상대방, 본인과 설정에 등록한 사용자를 아는 사람으로 보고 나머지 `i` 원소만 방별로 보낸다. 방이 여러 개면 마지막 MEMBER에 GETTOKEN을 붙이고, 대상이 없으면 GETTOKEN만 보낸다.

[추정] GETMETAS, 방별 MEMBER, MCHATLOGS는 요청할 목록이 비었을 때 생략한다. MEMBER와 MCHATLOGS에서 정수는 값마다 int32로 표현할 수 있으면 int32, 그 밖에는 int64를 쓴다. 로그인 직후 표본에는 작은 채팅 ID나 큰 멤버 ID, 0이 아닌 `sinces` 사례가 없다. 큰 멤버 ID는 24절에서 확인했다. GETMETAS의 채팅 ID는 기존 int64 인코딩을 유지한다.

### 8.2 동기화 상태

[추정] MCHATLOGS의 `sinces`에는 **로그인 전**에 저장한 방별 마지막 로그 ID를 사용하고, 값이 없으면 0을 보낸다. 이번 LOGINLIST가 알려 준 위치를 여기서 바로 쓰면 그 사이의 기록을 건너뛸 수 있다. LOGINLIST 요청 자체의 두 배열은 기존처럼 비워 둔다.

[관찰] `winqt_postlogin.json`의 두 방에서 `s`와 `ll`은 모두 마지막 로그 ID로 요약됐다. `winqt.json`의 MCHATLOGS 응답 필드 목록은 `chatLogs` 배열과 `eof`를 포함하지만 배열 원소의 원문은 없다.

[문서] `sources/mooo/internal/protocol/sessionlogin/page.go`는 `ll`과 `l.logId`를 비교한다. `sources/mooo/internal/protocol/mchatlogs/mchatlogs.go`는 `chatLogs`의 개별 문서에서 방과 로그를 식별한다.

[추정] 구현은 `ll`이 없으면 `s`를 쓰고, `l.logId`가 더 크면 그 값을 사용한다. 방별 위치는 기존 값, LOGINLIST의 위치, CHATONROOM의 `l`, MCHATLOGS·SYNCMSG 원소의 `chatId`·`logId`, MSG와 확인된 WRITE·FORWARD, 수정·삭제 공지의 위치 중 최댓값이다. 메타 리비전은 LOGINLIST의 `mmr`을 사용한다. 이 값들은 읽음 표시나 전체 기록을 빠짐없이 받았다는 보장이 아니다. 후속 페이지 요청 규칙은 확인되지 않았다.

[추정] 예제는 세션 파일명에 `.sync.json`을 붙인 별도 파일에 계정 식별자, 방별 마지막 로그 ID와 메타 리비전, 방 토큰(`room_tokens`)과 본인 읽음 위치(`read_watermarks`), 다음 발신 번호(`next_msg_id`, 10.5절), 최근 로그(`recent_logs`)를 저장한다. 이전 파일에 토큰·읽음 위치·최근 로그가 없으면 해당 표나 목록을 비워 둔다. 다른 계정의 파일이나 손상된 파일은 사용하지 않는다.

### 8.3 최근 로그 캐시

[추정] 저장된 위치 이후의 로그만 MCHATLOGS로 받으면 이전 실행에서 본 원문을 다시 얻지 못할 수 있다. 답장과 공유를 위해 방별로 `logId`가 가장 큰 200건(`RECENT_LOGS_PER_CHAT`)을 보관한다. 같은 방의 같은 ID는 한 건으로 갱신한다. 로드할 때도 같은 상한을 적용한다. 이 값은 클라이언트의 저장 정책이다.

[추정] MCHATLOGS·SYNCMSG의 로그, MSG 푸시, 요청과 식별자가 일치하는 WRITE·FORWARD 성공 응답을 캐시에 넣는다. 서버가 돌려준 `chatLog`를 우선한다. WRITE 응답에 발신 시각과 ID 등만 있으면 요청의 유형·본문·첨부와 로그인 계정 ID로 보완한다. 위치만 있는 이력과 통화 알림(51)은 캐시에 넣지 않는다. 통화 알림도 동기화 위치에는 반영한다.

[추정] 파일에는 메시지 본문과 첨부 원문이 평문으로 들어간다. 미디어 URL과 서명도 포함될 수 있으므로 비공개로 관리한다. 예제는 Unix에서 권한 0600으로 임시 파일을 새로 만들고 기록과 동기화를 마친 뒤 이름을 바꿔 기존 파일을 원자적으로 교체한다.

### 8.4 연결이 끊긴 뒤의 재접속

[관찰] 2026-12-20~22 공식 PC 앱의 LOCO 연결 38건을 비교했다. 처음 실행할 때는 CHECKIN 뒤 새 연결에서 `bg` 없이 LOGINLIST를 보냈다. [캡처 프록시의 유휴 시간 제한](../pc/mitm/README.ko.md#장시간-캡처)으로 연결이 끊기면 0.01~0.05초 안에 CHECKIN을 생략하고 직전 `host:port`로 다시 연결했다. CHECKIN 후 20~120분이 지나 `cacheExpire`(600 또는 3600초)를 넘긴 사례도 있었다.

[관찰] 재접속 LOGINLIST에서 달라진 것은 `appVer`와 `chatIds` 사이의 `bg: true`(BSON 불리언)뿐이었다. 이어 GETTOKEN → MCHATLOGS만 요청했다. SETST·GETMETAS·MEMBER·BLSYNC 요청은 없었고 PING 주기는 같았다.

[추정] 데몬은 온라인 상태가 60초 이상 이어진 뒤 재시도할 수 있는 통신 오류가 나면 직전 주소로 즉시 한 번만 접속한다. 더 짧은 세션이나 재접속 중 통신 오류에는 기존 대기 후 CHECKIN을 거친다. 주소는 메모리에만 둔다. CHANGESVR는 즉시 CHECKIN으로 돌아가고 KICKOUT 등 종료 오류는 재시도하지 않는다. 두 로그인 경로 모두 8.2절의 이력 위치를 쓴다.

[관찰] KICKOUT 본문은 `status:i32, reason:i32, errMsg?:string`이다. 같은 계정으로 다른 PC에서 로그인했을 때는 `reason=0`이고 `errMsg`가 없었다. 폰에서 원격 로그아웃했을 때는 `reason=3`, `errMsg`는 “모바일 카카오톡에서 원격 로그아웃 하였습니다.”였다.

[추정] 데몬은 KICKOUT 사유와 관계없이 재접속하지 않고 종료한다. `stopped` 이벤트와 마지막 로그에 받은 값만 `kick_reason`, `kick_message`로 남긴다. 다시 접속하려면 수동으로 로그인한다.

[관찰] 공식 PC 앱에서 로그아웃하면 SETST 뒤 LOCO 연결이 닫혔다. 별도의 LOCO 로그아웃 메서드는 보이지 않았다.

## 9. 프로필 비교표

| 근거 | 프로필 | 전송과 경로 | 계정·요청 특징 | 출처 |
|---|---|---|---|---|
| [관찰] | Windows `win_qt` | CHECKIN과 LOCO 모두 TLS 1.3. 세션 SNI는 `kakao.com` | `ko`, `KR`, `999`, CHECKIN `userId` int32, LOGINLIST에 `rp`와 `prtVer` | `loco/vectors/winqt.json` |
| [문서] | mooo `mac` | GETCONF·CHECKIN 조회에 TLS, 세션에 SecureV3 | `en`, `US`, `99999`, CHECKIN `userId` int64, LOGINLIST에 `revision`과 `bg`, `rp` 생략 | `sources/mooo/internal/client/session.go`, `sources/mooo/internal/client/wire.go`, `sources/mooo/internal/protocol/booking/booking.go`, `sources/mooo/internal/protocol/sessionlogin/bson.go` |
| [문서] | kakaobridge `win32` | LOCO를 TLS 소켓의 BSON 프레임으로 설명 | PC 세션으로 분류하며 국제 형식 계정 번호를 설명 | `sources/kakaobridge/docs/protocol-notes.md` §1, §3 |
| [문서] | kakaobridge `android` | LOCO를 TLS 소켓의 BSON 프레임으로 설명 | 등록을 유지하는 모바일 보조 기기. 국내 형식 계정 번호와 통신망 코드 사용 | `sources/kakaobridge/docs/protocol-notes.md` §1, §3 |

## 10. 메시징

[관찰] 기본 표본은 같은 Windows 버전의 본인 계정 간 송수신을 담은 `loco/vectors/winqt_messaging.json`에 근거한다. 전체 타임라인은 39개 프레임이다. 원문 바이트가 있는 22개는 클라이언트 요청 10개, 서버 응답 9개, 서버 푸시 3개다. 사용자·작성자·채팅 식별자와 수신 문구는 대체됐다. 읽음 상태는 별도 표본 `loco/vectors/winqt_readstate.json`의 36개 프레임과 `scenario`·`notes`를 함께 본다.

### 10.1 PING과 상태

[관찰] `frames`의 상대 시간은 LOGINLIST가 1.0초, 첫 PING이 601.0초다. 두 시점의 차이는 약 **600초**다. 그 사이 186.2초에 SETST 요청이 있었다. 세 번의 SETST 요청에서 `st`(int32)는 순서대로 1, 2, 1이었다.

[관찰] PING 요청의 본문은 빈 BSON 문서 5바이트(`05 00 00 00 00`)다. 서버는 같은 번호로 `status`(int32) 0을 보냈다.

[관찰] 8.4절의 각 세션에서 PING 간격은 정확히 600초였다(한 세션 최장 2시간 관찰). 최초 로그인 시 SETST는 1, 약 180초간 입력이 없으면 2, 입력하면 다시 1로 바뀌었다. 한 세션에서 수십 차례 전환되기도 했다. 한 방만 `sinces=[0]`으로 다시 조회한 MCHATLOGS의 간격은 703~1800초로 불규칙했다(10.4절).

[관찰] 공식 PC 앱의 일반 로그인 10회에서 CHECKIN을 기준으로 GET `more_settings`(약 −0.10초) → GET `friends/sync`(−0.06~+0.05초) → CHECKIN(0초) → LOGINLIST(약 +0.1초) → GET `zert/cert/v1/status/by-session`(약 +0.2초) → SETST 순이었다. 친구 동기화는 CHECKIN보다 조금 늦게 기록된 경우도 있었다.

[관찰] 매 PING과 동시에 talk-pilsner에 GET `/ping`, `/talk/friends/sync`, `/talk/account/more_settings`를, katalk에 POST `/win_qt/friends/diff.json`을 보냈다. `/s2event/publish`는 1800초마다, `bolt/log`·tiara·sentry는 이벤트가 있을 때 전송했다. 광고 배너가 보이는 동안 약 62초마다 갱신하고 `bimp`·`vimp`로 노출을 보고했다.

[추정] Rust의 `next_event`는 LOGINLIST를 기준으로 다른 송수신과 관계없이 600초마다 PING을 보낸다. 일반 로그인은 SETST 1을 보내고, `bg=true` 재접속은 첫 사용자 요청 직전까지 SETST를 생략한다. 상태가 2이거나 알 수 없으면 ACTION 전에 SETST 1을 한 번 보낸다. 입력 표시가 없는 발신도 전송 전에 상태를 확인한다. 입력과 발신 때마다 자리비움 타이머를 다시 시작하며 입력 표시 자체는 발신 횟수에 넣지 않는다. 일반 로그인이나 마지막 입력·발신 뒤 180초가 지나면 2로 바꾼다. 읽음·동기화는 상태를 바꾸지 않는다. 주기적으로 1로 바꾸거나 입력 시각을 무작위로 정해 활동을 꾸며내지 않는다. 호출자가 이벤트 처리를 멈추면 타이머도 처리되지 않는다.

[추정] 데몬은 일반 로그인 때 CHECKIN 연결을 열기 전에 talk-pilsner에 GET `/talk/account/more_settings`와 GET `/talk/friends/sync`를 차례로 보낸다. 두 요청의 초기 `since`는 0이다. 조회에 실패해도 로그인을 계속한다. 선택 사항인 zert 조회는 LOGINLIST 뒤에 한다. `bg=true` 재접속에서는 로그인 HTTP 요청을 모두 생략하고, 켜 둔 경우 `/listen` 구독만 다시 연다. 두 경로 모두 이후 600초마다 PING을 보낼 때만 GET `/ping` → 친구 동기화 → 설정 조회 → katalk의 POST `/win_qt/friends/diff.json` 순으로 요청한다. 친구 동기화의 `since`에는 직전 응답의 `syncTime`을, 설정 조회의 `since`와 `lastCalledAt`에는 직전 응답의 `since`와 직전 요청의 유닉스 시각(밀리초)을 넣는다.

[추정] `friends[].userId`를 모으고 `purgedFriends`를 제외한 뒤 JSON 배열을 URL 인코딩해 폼의 `friend_ids`로 보낸다. 응답의 `deleted_ids`와 `added_friends[].userId`도 반영한다. 친구 목록은 세션 메모리에만 두고 HTTP 본문은 추적 파일에 남기지 않는다. 이 요청은 SETST와 쓰기 횟수에 영향을 주지 않는다. 기기 식별자를 임의로 꾸미거나 사용 통계·광고 노출을 전송하지 않는다.

### 10.2 방 열기와 텍스트 발신

[관찰] 자리비움에서 입력을 시작하면 공식 앱은 SETST 1을 보내고 약 0.2~0.3초 뒤 ACTION을 보냈다.

[관찰] 기존 표본의 요청 순서는 CHATONROOM(12) → NOTIREAD(13) → ACTION(14) → WRITE(15) → NOTIREAD(16)였다. 괄호 안은 패킷 번호다. 각 요청에 같은 번호로 응답이 왔다. 아래의 i32·i64는 각각 부호 있는 BSON int32·int64다.

| 근거 | 메서드 | 요청 필드와 관찰값 | 응답 필드 |
|---|---|---|---|
| [관찰] | CHATONROOM | `chatId` i64, `token` i32 = 0 | 아래의 방 정보와 `status` i32 |
| [관찰] | NOTIREAD | `chatId` i64, `notiRead` 불리언 true, `watermark` i64 | `status` i32 = 0 |
| [관찰] | ACTION | `chatId` i64, `type` i32 = 1 | `status` i32 = 0 |
| [관찰] | WRITE | `chatId` i64, `extra` 빈 문자열, `msg` 문자열, `msgId` i32, `scope` i32 = 1, `type` i32 = 1 | `chatId` i64, `logId` i64, `sendAt` i32, `msgId` i64, `prevId` i64, `status` i32 = 0 |

[관찰] CHATONROOM 응답은 1,453바이트이며 필드 목록만 남았다. `c`, `u`, `ca`, `l`, `o`, `jsi`, `sui`, `i`는 i64이고 `t`, `mr`은 문자열이다. `a`와 `w`는 i64 배열, `f`는 불리언, `ti`와 `status`는 i32다. 배열 `m`에는 멤버 문서 두 개가 있었다.

[관찰] 각 멤버 문서에는 `userId`·`accountId`(i64), `nickName`·`countryIso`·`profileImageUrl`·`fullProfileImageUrl`·`originalProfileImageUrl`·`statusMessage`·`accessPermit`·`suspicion`(문자열), `memorial`·`suspended`(불리언), `type`·`ut`(i32)가 있었다.

[관찰] WRITE 요청의 `msgId`는 양의 10자리 i32였다. 응답은 같은 수를 i64로 돌려줬다. 발신 전 NOTIREAD의 `watermark`는 WRITE 응답의 `prevId`와, 발신 직후 NOTIREAD의 `watermark`는 응답의 새 `logId`와 같았다.

[추정] 발신 번호 규칙은 10.5절에 정리했다. ACTION은 입력 중 표시다(§24.1). 읽음 통지가 발신에 필요한지는 미확인이다. WRITE 응답이 없으면 전달 여부가 불확실하다.

#### 10.2.1 텍스트 서식과 전체보기

[관찰] 2026-12-22 본인 계정 간에 공식 모바일 앱에서 보낸 텍스트를 자체 클라이언트의 로컬 `inspect`로 확인했다. type 1 WRITE의 `extra`(첨부 JSON)에 서식 범위가 들어간다.

- [관찰] `richText` 객체의 선택 키 `bold`(굵게), `italic`(기울임), `strike`(취소선)는 각각 `[start, length]` 쌍의 배열이다. 네 글자에 굵게와 취소선을 겹친 표본은 `{"bold":[[0,4]],"strike":[[0,4]]}`, 네 글자를 기울인 표본은 `{"italic":[[0,4]]}`였다.
- [관찰] `spoilers`는 시작 위치 `loc`와 길이 `len`을 담은 객체의 배열이다. “스포일러 스포”에서 마지막 “스포”를 가리면 `[{"len":2,"loc":5}]`였다.
- [관찰] 세 글자 전체에 세 서식과 스포일러를 함께 적용한 `extra`는 `{"richText":{"bold":[[0,3]],"italic":[[0,3]],"strike":[[0,3]]},"spoilers":[{"len":3,"loc":0}]}`였다.

[관찰] 자체 클라이언트에서 `msg`에 “ab굵게cd”, `extra`에 `{"richText":{"bold":[[2,4]]}}`를 넣어 type 1 WRITE를 보냈다. 서식에 별도 서명을 붙이지 않아도 서버가 수락했고, 공식 모바일 앱은 “굵게cd” 네 글자를 굵게 표시했다. 시작 위치는 0부터 세며 두 번째 값은 길이다. 이 한 건으로 서버의 다른 검증 여부는 알 수 없다.

[관찰] `richText`의 시작 위치는 UTF-16 코드 단위로 센다. `😀ab굵게`에 `bold=[[3,2]]`를 보내면 Android 앱에서 `b굵`이 굵게 보였다(😀는 두 단위). 길이도 같은 단위다. `가😀나다`에 `bold=[[0,3]]`을 보내면 `나`는 굵어지지 않았다. `spoilers`의 `loc`과 `len`도 UTF-16 단위다. `😀ab가려요`에 `loc=3,len=2`를 보내면 `b가`가, `가😀나다`에 `loc=0,len=3`을 보내면 `가😀`만 가려졌다. 굵게와 스포일러를 같은 범위에 넣으면 눌러서 펼친 뒤 굵게 보였다. 2026-12-22에 Android 앱에서 확인했다.

[관찰] “제목…”과 ‘전체보기’ 버튼이 보인 메시지는 `extra`가 `{}`인 일반 텍스트(type 1)였다. 본문에는 “제목” 뒤에 U+034F(COMBINING GRAPHEME JOINER)가 약 500개 이어지고 그 뒤에 접힌 내용이 있었다. 약 508자 분량의 이 본문은 별도 첨부나 업로드 없이 클라이언트가 접어 표시했다.

[미확인] 수천 자 이상의 본문을 장문 첨부로 따로 업로드하는지는 시험하지 않았다.

### 10.3 수신과 서버 푸시

[관찰] 서버에서 DECUNREAD → SYNCACTION → MSG 순서로 들어온 뒤 클라이언트가 NOTIREAD(17)를 보냈다. DECUNREAD의 `watermark`는 앞서 보낸 메시지의 `logId`와 같았다. 마지막 NOTIREAD의 `watermark`는 방금 받은 MSG의 `logId`와 같았다.

| 근거 | 푸시 | 필드 |
|---|---|---|
| [관찰] | DECUNREAD | `chatId`·`userId`·`watermark` i64, `serviceId` null, `status` i32 |
| [관찰] | SYNCACTION | `userId`·`chatId` i64, `type` i32 = 1, `logId` i64, `status` i32 |
| [관찰] | MSG | `chatId`·`logId` i64, `chatLog` 문서, `noSeen`·`silence` 불리언 false, `status` i32 |
| [관찰] | MSG 안의 `chatLog` | `logId`·`chatId`·`authorId` i64, `type`·`sendAt` i32, `message`·`attachment` 문자열, `prevId`·`msgId` i64, `revision`·`scope` i32 |

[관찰] MSG 바깥과 `chatLog` 안의 `chatId`와 `logId`는 각각 일치했다. 푸시의 패킷 번호는 크고 비연속적이었다. 벡터의 `push`는 프레임별 분류 정보이며 22바이트 헤더에는 별도의 푸시 비트가 관찰되지 않았다. 이 표본의 SYNCMSG(18)는 타임라인에만 있다. 10.4절의 별도 표본에는 요청·응답 원문이 있다.

[추정] DECUNREAD의 `userId`로 읽은 사람을 구분한다. 요청 응답을 기다리는 동안 다른 번호로 도착한 푸시는 순서대로 보관하고 메서드 이름으로 종류를 구분한다.

[관찰] 12월 22일 PC 방장 시험에서 본 피드의 `authorId`는 모두 행위자였다. 부방장 지정·내보내기는 방장, 입장은 입장한 회원, 게시물·일정·팀채팅 생성은 만든 사람이었다. 대상은 본문의 `member`·`members`·`eventUser` 등을 유형별로 확인한다. [22절](#22-채팅봇)의 봇 변경은 Rust가 `eventUser`를 행위자로 해석한다. [24.4절](#244-방장-위임과-설정-변경)의 기존 `feedType=27`에는 `authorId=0`인 사례도 있다.

[관찰] 관리 요청 후 서버가 피드를 생성했다. PC가 `type=0`을 직접 발신한 사례는 없었다. [미확인] Rust `send_raw`는 이 유형을 의도적으로 거부한다. 서버가 직접 발신을 수락하는지는 시험하지 않았다. 이런 권한 검사는 승인된 버그 바운티 범위에서만 다룬다.

### 10.4 방 열기, 자동 읽음과 발신 제한

[관찰] `winqt_messaging.json`에서 ACTION은 644.4초, WRITE는 649.1초에 기록됐다. MSG와 그 뒤 NOTIREAD 요청은 모두 666.9초에 기록됐고 응답은 667.0초에 왔다. 동일한 방에서 두 번째 발신을 한 기록은 없다.

[관찰] `winqt_readstate.json`에서 닫힌 방에 ‘테스트 01’이 도착했을 때 NOTIREAD와 SYNCMSG는 없었다. 방을 열자 CHATONROOM(24) → NOTIREAD(25) → SYNCMSG(26) 순서로 요청했다. NOTIREAD의 `watermark`는 최신 `logId`였다. 방 창을 닫을 때는 패킷이 없었다.

[관찰] 메모에 따르면 CHATONROOM의 `token`은 첫 요청에서 i32 0이고 다음부터 같은 방의 이전 응답 `o`값이다. 36개 프레임에는 재진입 한 번만 들어 있다. 요청의 `token`은 i32 1797759836, 응답의 `o`는 같은 값의 i64였다. 응답 키 순서는 `c, u, ca, l, t, o, jsi, mr, sui, a, w, f, i, ti, status`였다. `l`은 최신 로그 ID이고 `a[i]`는 회원 ID, `w[i]`는 그 회원의 읽음 위치다.

[관찰] 이 일반 1:1 표본에서 SYNCMSG의 BSON 키 순서와 정수 폭은 `chatId` i64 → `cnt` i32 → `cur` i64 → `max` i64다. `max`는 최신 로그 ID이고 `cnt`는 `cur < logId ≤ max`인 로컬 보유 로그 수다. 두 응답 모두 `isOK` 불리언 true, `chatLogs` null, `lastTokenId` i64, `status` i32 0이었다.

| 근거 | 요청 | `cur` | `max` | `cnt` |
|---|---|---|---|---|
| [관찰] | 방 열기(26) | CHATONROOM의 본인 `w` | ‘테스트 01’ ID | 4 |
| [관찰] | 주기 동기화(33) | 직전 SYNCMSG의 `max` | ‘테스트 02’ ID | 1 |

[관찰] 방을 연 시각(21:10:33) 기준으로 60초마다 새 로그가 있을 때만 동기화했다. 화면이 꺼지고 SETST가 2인 상태에서도 ‘테스트 02’ 수신(862.434초) 직후 NOTIREAD(862.472초)를 보냈다. SYNCMSG는 21:20:33(882.966초)에 보냈다. 그 전까지 새 로그가 없는 주기에는 보내지 않았다.

[관찰] PC에서 방을 닫고 본인 Android에서 읽자 `DECUNREAD.userId`가 본인인 푸시가 왔다. PC는 추가 요청 없이 미읽음 표시를 지웠다. `serviceId`에는 null과 정수 0이 모두 보였다. 이때 ‘테스트 03’의 MSG에만 불리언 `pushAlert=false`가 있었고 앞의 두 MSG에는 키가 없었다.

[관찰] 방을 열 때 talk-pilsner의 `/messaging/chats/{chatId}/chat-log/meta/sync-meta`와 `/messaging/chats/{chatId}/chat-log/meta`에 HTTP GET을 보냈고 주기 동기화 때도 전자를 조회했다. 약 3분간 입력이 없으면 SETST가 2, 입력 시 1이었다. PING 두 건의 간격은 600초였다. 두 번째 PING 때 PlusChat 한 방만 MCHATLOGS(`sinces=[0]`)로 조회했고 HTTP `s2event/publish`도 기록됐다.

[추정] 구현은 `--listen <초> --open <방>`에서 방을 열고 중복 열기는 생략한다. 발신만 할 때는 10.2절의 순서를 유지한다. `--listen`만 지정하면 방을 열지 않는다. 공식 앱과 달리 메타 HTTP 조회, PING에 동반된 PlusChat 조회와 HTTP 이벤트 발행은 수행하지 않는다.

[추정] 방 토큰을 모르거나 i32로 표현할 수 없으면 0을 쓴다. 본인 `w`가 없으면 NOTIREAD 전에 저장한 읽음 위치를 사용하고 이 값도 없으면 0으로 시작한다. 본인 DECUNREAD와 확인된 NOTIREAD는 읽음 위치를 전진시키며 SYNCMSG의 기준점은 바꾸지 않는다. 최신 로그 ID가 본인 읽음 위치보다 크면 미읽음으로 표시한다. 수신기는 `pushAlert=false`에만 `(no alert)`를 붙인다.

[추정] SYNCMSG가 배열을 돌려주면 같은 방의 로그를 8.3절의 캐시에 합친다. 캐시에서 빠진 로그는 `cnt`에 포함하지 않는다. 단일 스레드에서 놓친 주기는 한 번으로 합치고 다음 기준 시각은 유지한다. Windows의 `isOK=false` 처리와 누락 이력의 후속 조회 방식은 미확인이다.

[추정] 일반 텍스트 발신은 짧은 입력을 가정해 ACTION(1) 한 번과 입력 대기 후 WRITE를 보내고, 성공 응답의 새 로그 ID로 NOTIREAD를 보낸다. 대기는 유니코드 스칼라 한 개당 120 ms를 계산해 1~6초로 제한한다. 관찰한 4.7초를 재현하는 공식 계산식은 아니다. 읽음 통지가 실패해도 이미 확인한 WRITE 위치는 유지한다.

[추정] 열린 방의 MSG는 수신 처리 시 바로 해당 로그 ID로 NOTIREAD를 보낸다. 다른 응답을 기다리거나 입력 대기 중에도 처리한다. 수신 자동 읽음을 끄면 MSG에 따른 통지만 생략한다. 닫힌 방의 MSG도 위치와 캐시를 갱신한다. 닫힌 방에 대한 NOTIREAD와 SYNCMSG는 명시적 요청도 전송 전에 거절한다. 단일 스레드 호출자가 수신 처리를 멈춘 시간까지 포함해 0.1초 이내를 보장할 수는 없다.

[추정] 로컬 기본 제한은 세션 전체에서 WRITE와 FORWARD를 합쳐 발신 간격 최소 1.5초, 직전 60초 동안 최대 10회다. 전송 결과가 불확실한 시도도 센다. 초과 시 기다리거나 다시 보내지 않고 오류를 반환한다. 세션을 새로 만들면 횟수는 초기화된다. 서버의 제한값은 확인되지 않았다. KICKOUT 또는 CHANGESVR를 받으면 해당 세션의 전송을 중단한다. 세션 자체는 요청을 다시 보내지 않는다. 데몬의 재접속 정책은 8.4절과 같다.

### 10.5 발신 번호(`msgId`) 카운터

[관찰] `winqt_emoticon.json`의 PC WRITE는 813427144, `winqt_reply.json`의 세 WRITE는 차례로 813427145, 813427146, 813427147이었다. 헤더의 패킷 번호는 세 답장에서 13, 21, 26으로 달랐다. 요청의 `msgId`는 양의 i32이고 응답에서는 같은 값을 i64로 돌려줬다.

[문서] 이 작업의 동작 명세에 따르면 PC는 WRITE와 WRITEMEDIA에 같은 카운터를 쓰고 앱을 다시 시작해도 이어서 사용한다. 위 답장 벡터만으로는 재시작 전후 값이나 WRITEMEDIA의 동작을 검증할 수 없다.

[관찰] `winqt_forward.json`의 Android 발신 MSG 네 건에서 `msgId - ((sendAt × 1000) mod 2³¹)`은 순서대로 84,720, 84,520, 84,520, 84,920이었다. 같은 벡터의 win_qt FORWARD는 원본 `logId`를 `msgId`로 사용했고 WRITE 카운터를 소비하지 않았다.

[추정] Android의 값은 밀리초 시각의 하위 31비트에 약 85초의 시계 차이를 반영한 값과 가깝다. 네 표본만으로 생성식이나 시계 차이의 원인을 확정할 수 없다. win_qt의 기기별 WRITE 카운터와 구별한다.

[추정] 구현은 저장한 다음 번호가 없으면 첫 WRITE 때 `generate_msg_id()`로 1~2147483647 중 하나를 고른다. 이후 WRITE·WRITEMEDIA 전송 시도마다 1씩 증가시키고 최댓값 다음에는 1로 돌아간다. 텍스트·이모티콘·답장·텍스트 공유가 이 값을 공유한다. 원시 WRITE·WRITEMEDIA 요청에 양의 i32 `msgId`를 지정하면 그 값의 다음 번호부터 이어 간다.

[추정] 발신 제한으로 거절하면 번호를 쓰지 않는다. 전송을 시도하면 응답을 받지 못해도 해당 번호를 소비한다. 예제는 실행 결과를 저장할 때 계정별 동기화 파일에 다음 번호를 기록한다. 기존 파일에 필드가 없거나 값이 `null`이면 초기 상태로 읽는다. 저장 전 강제 종료나 여러 프로세스의 동시 발신은 다루지 않는다.

## 11. 이모티콘

[관찰] `loco/vectors/winqt_emoticon.json`에는 Windows PC가 보낸 WRITE 요청과 그 응답, 휴대전화에서 보낸 이모티콘을 PC가 받은 MSG 두 건이 있다. 계정과 채팅 식별자는 대체됐다. 문구를 동반한 MSG의 본문은 같은 길이의 대체 문자열이다.

### 11.1 Windows 발신

[관찰] 이모티콘을 선택했을 때 ACTION(`type` = 1)을 보내고 약 6초 뒤에 WRITE를 보냈다. 뒤이어 NOTIREAD가 나갔다. 상대방이 입력 중일 때 SYNCACTION 푸시가 약 5초 간격으로 들어왔다는 기록도 있다.

[관찰] WRITE 요청의 BSON 키 순서는 `chatId`(int64), `extra`(문자열), `msg`(빈 문자열), `msgId`(int32), `scope`(int32 값 1), `type`(int32 값 20)이었다. 이 사례의 `msgId`는 양의 9자리 정수였고 응답에는 같은 값이 int64로 담겼다. 텍스트 사례에서 본 10자리와 다르다.

[관찰] `extra`는 공백 없이 직렬화한 JSON 문자열이다. 이 표는 실제 키 순서와 자료형을 나타낸다.

| 근거 | 키 | JSON 자료형 | 값 |
|---|---|---|---|
| [관찰] | `alt` | 문자열 | `카카오 이모티콘` |
| [관찰] | `height` | 문자열 | `"360"` |
| [관찰] | `msg` | 문자열 | `""` |
| [관찰] | `name` | 문자열 | `(이모티콘)` |
| [관찰] | `path` | 문자열 | `<pack>.emot_<nnn>.webp` |
| [관찰] | `sound` | 문자열 | `""` |
| [관찰] | `type` | 문자열 | `animated-sticker/digital-item` |
| [관찰] | `welcome` | 불리언 | `false` |
| [관찰] | `width` | 문자열 | `"360"` |

[추정] 문구를 함께 보내는 PC 요청은 관찰하지 못했다. 구현은 동반 문구를 BSON `msg`에 넣고 JSON 안의 `msg`는 빈 문자열로 유지한다. 문구가 없으면 두 값 모두 빈 문자열이다. 한글 등 비ASCII 문자는 UTF-8로 유지하고 큰따옴표, 역슬래시, 제어 문자는 JSON 규칙에 따라 이스케이프한다.

[추정] 이모티콘도 텍스트와 같은 방 열기, 읽음 통지, WRITE 제한을 적용한다. ACTION 응답 후 기본 대기 시간은 설정 가능한 2초다. 한 번 관찰한 6초가 서버 요구 시간인지는 알 수 없다. 예제는 사용자가 해당 계정으로 보유한 이모티콘 경로를 지정한다고 가정하며 보유 여부를 별도로 조회하지 않는다.

[관찰] 현재 벡터에서 Windows PC의 이모티콘 WRITE는 20번 한 건이다. **25번 대형 이모티콘을 PC에서 발신한 WRITE는 관찰하지 못했다.** 휴대전화가 보낸 MSG의 첨부 형식만으로 PC 발신 형식을 확인할 수 없다.

[추정] `Session::send_emoticon`은 관찰된 20번 발신 형식인 `animated-sticker/digital-item`과 360×360 크기만 허용한다. 다른 분류나 크기는 방 열기와 읽음 통지 전에 거부한다. 이는 구현 범위이며 서버의 크기 제한은 미확인이다. 25번은 수신만 지원한다. 파일 경로만으로 상품 종류나 실제 크기를 판별하지 않는다.

[관찰] 2026-12-22 휴대전화가 보낸 12번의 첨부(`alt,emoticonItemPath,name,path,type="image/png"`)를 그대로 `extra`에 넣고 빈 `msg`로 type 12 WRITE를 보내자 서버가 수락했고 Android 앱에 이모티콘이 표시됐다. 발신 계정이 보유한 이모티콘으로만 시험했다. PC 공식 앱의 12번 발신 형식은 여전히 관찰하지 못했다.

[관찰] 같은 정지 이모티콘에 `width`와 `height`를 540으로 넣어 12번으로 보내면 Android 앱에서 보통 크기로 보였고, `xconVersion=1`까지 넣어 25번으로 보내면 크게 보였다. 12번에서는 크기값이 쓰이지 않는다. 25번에 PNG 경로와 `image/png`를 써도 서버가 수락했다. 25번에서 높이만 300으로 줄이면 그림은 비율을 유지한 채 540×540일 때의 약 0.55배(300÷540)로 작아졌다. 누르는 영역은 가로로 길어졌다. 즉 25번의 `width`와 `height`는 표시 영역의 비율을 정하고 그림은 비율을 유지한 채 그 안에 맞춰진다. [미확인] 두 값을 같은 비율로 줄이거나 `xconVersion`을 빼면 어떻게 되는지는 시험하지 않았다.

[관찰] 25번 WRITE 응답에는 `chatLog`가 있었고 서버가 첨부의 키 순서를 바꿨다. 요청에 이미 있던 `emoticonItemPath`가 같은 값으로 한 번 더 들어가 키가 중복됐다. 12번 응답에는 `chatLog`가 없었다. `emoticonItemPath`를 빼고 25번을 보내면 서버가 `path`와 같은 값으로 채워 한 번만 들어갔다. Rust의 첨부 해석기는 문자열 값이 같은 중복 키만 허용한다.

### 11.2 휴대전화 발신 메시지 수신

[관찰] `loco/vectors/winqt_emoticon.json`에 있는 MSG 두 건과 `loco/vectors/winqt_emoticon_large.json`에 있는 대형 이모티콘 MSG 세 건 모두 `chatLog.attachment`가 JSON 문자열이었다. 공통 키는 `path`, `alt`, `emoticonItemPath`, `name`, `type`이다. 각 메시지에서 두 경로 값은 같았다. 휴대전화 첨부의 `type`에는 이미지 MIME 형식이, PC 발신 `extra.type`에는 상품 분류가 들어 있었다.

| 근거 | BSON `chatLog.type` | 첨부 JSON `type` | `chatLog.message` | 첨부 크기와 버전 |
|---|---:|---|---|---|
| [관찰] | 12 | `image/png` | 동반 문구 | 크기와 버전 필드 없음 |
| [관찰] | 20 | `image/webp` | 빈 문자열 | 크기와 버전 필드 없음 |
| [관찰] | 25 | `image/webp` | 세 건 모두 빈 문자열 | `width`, `height`, `xconVersion` 모두 JSON 숫자 |

[관찰] 25번 세 건의 너비×높이는 전송 순서대로 300×540, 540×300, 540×540이었다. 세 건 모두 `xconVersion`은 숫자 1이었다. 11.1절의 PC 발신 20번 `extra`에서는 `width`와 `height`가 문자열 `"360"`이었고 `xconVersion`은 없었다.

[관찰] 벡터의 메모에는 친구 추가 환영 이모티콘도 12번으로 관찰됐고 첨부에 `welcome`이 더 있었다고 적혀 있다. 이 환영 메시지의 원문 프레임은 없다.

[관찰] 오픈채팅에서 12번은 정지 PNG, 20번은 선택 문구와 `kid` 배열이 있는 WebP, 25번은 `width,height,xconVersion=1,kid`가 있는 애니메이션 WebP다. 20번과 25번 표본에는 `emoticonItemPath`가 없었다(`winqt_openchat2.json` notes.emoticons, 12번 MSG는 `winqt_openchat.json`).

[추정] 20번과 25번에 모두 WebP가 있어 종류는 BSON `chatLog.type`으로 구분한다. 첨부만 파싱하면 종류를 비워 둔다. `xconVersion`의 의미와 다른 허용값은 미확인이다.

[추정] 첨부에서 필수인 값은 비어 있지 않은 문자열 `path` 하나로 정했다. 너비와 높이는 각각 부호 없는 32비트 범위의 JSON 정수 또는 십진 숫자 문자열로 읽는다. 숫자가 아닌 문자열, 음수, 소수, 범위를 넘는 값은 해당 필드만 `None`으로 둔다. `xconVersion`은 부호 있는 64비트 JSON 정수만 읽고 없거나 잘못된 경우 `None`으로 둔다. 이 선택 필드가 잘못돼도 경로와 동반 문구를 유지한다. 단독 이모티콘에서는 정수 배열 `kid` 외의 중첩 객체·배열, 문자열 값이 같지 않은 중복 키, 잘못된 이스케이프를 거부한다.

### 11.3 이미지와 썸네일 주소

[관찰] 이미지 주소는 `https://item.kakaocdn.net/dw/<pack>.emot_<nnn>.<ext>`, 썸네일 주소는 `https://item.kakaocdn.net/dw/<pack>.thum_<nnn>.png`였다. 세 자리 번호의 앞쪽 0도 유지됐고 인증 정보 없이 요청했다. 대형 이모티콘의 관찰 메모에도 같은 이미지와 썸네일 경로 규칙이 기록돼 있다.

[추정] 주소 생성기는 숫자로 된 팩 번호, 세 자리 숫자, 영문자와 숫자로 된 확장자만 허용한다. 두 URL을 문자열로만 만들고 파일을 내려받지 않는다.

## 12. 답장(type 26)

### 12.1 Windows 발신

[관찰] `loco/vectors/winqt_reply.json`의 PC 답장은 WRITE 한 건이다. BSON 키는 `chatId`(i64), `extra`(JSON 문자열), `msg`(답장 본문), `msgId`(i32), `scope`(i32 값 1), `type`(i32 값 26) 순서였다. JSON 키는 각 객체 안에서 정렬됐고 구분자 주위에 공백이 없었다. 한글은 UTF-8 그대로였다.

[관찰] 기본 인용 정보는 다음 순서다.

| 근거 | 키 | 값 |
| --- | --- | --- |
| [관찰] | `src_linkId` | 0 |
| [관찰] | `src_logId` | 인용한 로그의 `logId` 정수 |
| [관찰] | `src_message` | 인용한 본문 또는 미리보기 문자열 |
| [관찰] | `src_type` | 인용한 로그의 `type` 정수 |
| [관찰] | `src_userId` | 인용한 글쓴이의 `authorId` 정수 |

[관찰] 대형 이모티콘(25)의 미리보기는 `이모티콘`이었다. 답장을 다시 인용하면 `src_type`은 26이고 `src_message`에는 바로 앞 답장의 본문만 들어갔다. 이전 인용 정보와 첨부 이모티콘은 이어지지 않았다.

[관찰] 본문과 함께 이모티콘을 붙인 PC 답장도 26번 WRITE 한 건이었다. `src_*` 앞에 `attach_content`, `attach_only`(false), `attach_type`(20)이 들어갔다. `attach_content`의 키 순서는 `height`, `name`, `path`, `sound`, `width`였다. 높이와 너비는 각각 정수 360이고 `sound`는 빈 문자열이었다. 단독 20번 WRITE의 크기 값은 문자열이다.

### 12.2 수신과 인용 대상 선택

[관찰] PC WRITE 응답은 `chatLog` 안에 `sendAt`, `msgId`, `prevId`와 본문, 첨부를 담았다. `attachment`의 인용 키 순서는 `src_linkId`, `src_userId`, `src_logId`, `src_type`, `src_message`로 바뀌었다. 이모티콘을 붙인 경우 `emoticonItemPath`가 추가됐고 값은 `attach_content.path`와 같았다.

[관찰] 휴대전화의 MSG에는 `src_linkId`가 없고 `src_spoilers`가 빈 배열이었다. 문구가 있는 12번을 인용한 사례에는 발신자가 만든 미리보기 문자열이 들어갔다. 이모티콘만 붙인 답장은 본문이 `(이모티콘)`, `attach_only`가 true, `attach_type`이 12였다. `attach_content`에는 `name`, `type`(`image/png`), `path`만 있었다.

[추정] 수신 시 키 순서와 관계없이 양의 정수 `src_logId`만 필수로 읽는다. 발신 미리보기는 12·20·25번에 `이모티콘`을 쓰고 텍스트와 답장에는 본문을 쓴다. PC의 12·20번 미리보기는 미확인이다. 51번의 통화 정보는 인용하지 않는다.

[추정] `--reply <chat_id> <log_id> <text>`는 8.3절의 캐시에서 방 ID와 로그 ID가 모두 일치하는 원문을 인용한다. 이전 실행에서 받은 로그와 직접 보낸 로그도 대상이다. 일치하는 인용 정보가 없으면 방을 열거나 발신하지 않고 오류를 반환한다. 발신 순서와 제한은 10.4절의 텍스트와 같다.

## 13. 보이스톡 알림(type 51)

[관찰] `loco/vectors/winqt_call.json`의 두 MSG는 `chatLog.type`이 51이고 각 로그의 `message`와 `attachment`에 같은 JSON이 들어갔다. `type`이 `invite`이면 수신 초대이고, 받기 전에 발신자가 끊으면 `canceled`가 도착했다. 공식 화면에는 부재중으로 표시됐다. 두 알림의 `callId`는 같은 문자열이고 `duration`은 모두 0이었다.

[관찰] 벡터 메모에 따르면 통화 미디어는 별도의 KakaoVox 엔진이 처리하고 TLS 인증서 고정(핀닝)을 적용한다.

[추정] 구현 범위는 알림 표시까지다. `message`를 먼저 읽고 파싱할 수 없으면 `attachment`를 읽는다. `CallEvent`에는 종류, 문자열 통화 ID와 통화 시간만 담는다. 알 수 없는 종류는 원문 종류 문자열로 보존한다. 서버 주소와 `cdrToken`은 이 구조체에 보관하지 않는다. 통화 연결, 미디어 처리, 통화 결과 보고는 수행하지 않는다.

## 14. 공유(WRITE·FORWARD)

### 14.1 수신 표시

[관찰] `loco/vectors/winqt_forward.json`의 첫 두 MSG에서 공유한 텍스트와 사진은 각각 원래 `type` 1과 2를 유지했다. 텍스트의 `chatLog.attachment`는 정확히 `{"f":true}`였다. 사진에는 원래 미디어 키(`k`, `rsc`), `url`, `thumbnailUrl`, `expire`, `hfac`, `rt`(`vk`) 등과 함께 `"f":true`가 있었다. 두 MSG의 `noSeen`은 각각 true와 false였다.

[관찰] 세 번째 MSG는 공유 사진에 대한 일반 답장(26)이었다. `src_type`은 2, `src_message`는 `사진`이고 답장 자체에는 `f`가 없었다.

[관찰] 여섯 번째 프레임은 Android 외부 앱(UnicodePad)에서 빈 문자열을 공유해 저장된 MSG다. `type`은 1, `message`는 `""`, `attachment`는 `{"f":true}`였다.

[추정] 수신기는 빈 본문도 공유 메시지로 표시한다. 발신 시 텍스트(1)와 답장(26)의 본문이 비었거나 유니코드 공백뿐이면 CLI는 로그인 전에, 세션은 방 열기와 ACTION 전에 거절한다. 단독 이모티콘(20)의 빈 본문은 허용한다.

[추정] `ChatLog::is_forwarded()`는 첨부 JSON 최상위의 `f`가 불리언 true일 때만 참이다. 예제 수신기는 이때 `[shared]`를 표시한다.

### 14.2 Windows 발신과 응답

[관찰] `winqt_forward.json`에는 사진 공유가 기록됐다. 후속 `winqt_edit_delete.json`의 `share_menu` 메모에 따르면 본인 텍스트와 미디어에는 공유 항목이 있었고 앞서 확인한 상대의 답장(26)에는 없었다. 2026-12-20 자체 클라이언트 실험에서 텍스트(1) FORWARD의 응답은 `status = -203`이었고 사진(2)은 성공했다. 공식 PC에서 다시 동기화한 사진 공유와 답장(26)은 공식 클라이언트가 보낸 로그와 같은 형식이었다.

[관찰] `winqt_edit_delete.json`에서 PC가 수정한 텍스트를 공유할 때 WRITE(55) 한 건을 보냈다. 키 순서는 `chatId` i64, `extra` 문자열 `"null"`(네 글자), `msg` 문자열, `msgId` i32, `noSeen` 불리언 true, `scope` i32 1, `type` i32 1이다. 일반 텍스트 WRITE의 빈 `extra`와 달랐다. 원본 ID나 `f` 표시는 없었고 직전 CHATONROOM·ACTION과 직후 NOTIREAD도 없었다.

[관찰] 앱 재시작 전 마지막 WRITE 번호는 813427147이었다. 재시작 후 두 일반 WRITE는 813427148과 813427149, 텍스트 공유는 813427150이었다. 그 사이의 MODIFYMSG·DELETEMSG는 번호를 소비하지 않았다.

[관찰] PC가 두 번째 MSG의 사진을 공유할 때 FORWARD(44) 한 건을 보냈다. 직전에 CHATONROOM·ACTION이 없었고 직후에 NOTIREAD도 없었다. 요청의 BSON 키 순서는 다음과 같다.

| 근거 | 키 | BSON 형식과 값 |
|---|---|---|
| [관찰] | `chatId` | i64 대상 방 ID |
| [관찰] | `extra` | 문자열, `"f":true`를 포함한 원본 `attachment` 그대로 |
| [관찰] | `fromChatId` | i64 원본 방 ID |
| [관찰] | `fromLogId` | i64 원본 `logId` |
| [관찰] | `msg` | 문자열, 원본 `message` |
| [관찰] | `msgId` | i64, `fromLogId`와 같은 값 |
| [관찰] | `noSeen` | 불리언 true |
| [관찰] | `type` | i32 원본 유형, 이 사례는 2 |

[관찰] 응답에는 대상 `chatId`, 새 `logId`, `chatLog`, `noSeen` true, `status` 0이 있었고 `authorNickname`, `notiRead`, `li`는 null이었다. `chatLog.msgId`는 원본 `logId`였다. 서버가 돌려준 첨부에서 `f`, `rsc`, `hfac`, `rt`가 빠지고 URL 서명과 만료 시각이 바뀌었다. 벡터 메모에 따르면 PC는 이어서 GETTRAILER로 사진을 받았다.

[추정] `--forward <from_chat_id> <log_id> <to_chat_id>`는 8.3절의 캐시에서 원본 방과 로그 ID가 모두 일치하는 로그를 찾는다. 텍스트(1)는 WRITE로, 사진(2)은 FORWARD로 공유한다. 원본이 없거나 삭제됐거나 본문이 공백뿐인 텍스트이거나 답장(26) 등 다른 유형이면 로그인 전에 거절한다. 캐시가 비어 있으면 먼저 `--listen`으로 최근 로그를 동기화한다. 로그인 후와 선택 대기 후에도 원본을 확인한다. 사진은 첨부를 다시 직렬화하거나 공유 표시를 추가하지 않는다.

[추정] 구현은 10.4절의 발신 제한과 이모티콘 선택 대기(기본 2초)를 적용한다. FORWARD의 실제 선택 시간은 미확인이다. 응답의 대상 방과 발신 번호(사진은 `chatLog.msgId`, 텍스트는 `msgId`)를 확인한 뒤 대상 방의 로그 위치와 캐시를 갱신한다. 사진 업로드나 GETTRAILER 다운로드는 수행하지 않는다.

## 15. 카드(type 71)

[관찰] `winqt_forward.json`의 `forwarded_templates`에는 휴대전화에서 공유한 이용제한 안내와 오픈채팅 링크 카드가 있다. 두 첨부 모두 원래 템플릿을 유지했고 `P.FW`는 true였다. 최상위 `f`는 두 건 모두 없었다.

[관찰] 두 카드의 첨부 JSON에서 확인한 구조는 다음과 같다.

| 근거 | 경로 | 내용 |
|---|---|---|
| [관찰] | `P.TP`, `P.SID`, `P.ME` | 종류(`Feed`), 서비스(`plusfriend_tms` 또는 `openchat_weblink`), 요약 |
| [관찰] | `P.A` | `version`, `code`, `createdAt`이 있는 서명 객체 |
| [관찰] | `C.TI.TD.T`, `C.TI.TD.D` | 제목과 설명. 오픈채팅 카드의 설명은 빈 문자열 |
| [관찰] | `C.THL[].TH` | 썸네일 너비 `W`, 높이 `H`, 주소 `THU`. 오픈채팅 사례는 300×150 |
| [관찰] | `C.BUL[].BU.T`, `C.BUL[].L` | 버튼 문구와 링크 모음 |
| [관찰] | `C.TI.L`, `C.THL[].L` | 오픈채팅 카드의 제목과 썸네일에도 링크 모음이 있음 |

[관찰] 오픈채팅 카드의 `L`에서 `LPC`·`LMO`는 HTTPS 주소이고 `LCA`·`LCI`·`LCP`·`LCM`은 `kakaoopen://join` 주소다. 이용제한 안내 버튼의 `LCA`·`LCI`·`LMO`·`LPC`는 모두 같은 HTTP 주소였다.

[추정] `P.FW`는 템플릿의 공유 가능 여부로 해석한다. 이 값만으로 실제 공유 이력을 판정하거나 `[shared]`를 표시하지 않는다. 14.1절의 최상위 `f` 표시는 단서이며, 표시가 없어도 공유된 카드일 수 있다.

[추정] 수신 전용 `Card`는 버튼마다 `LPC`를 우선하고 없으면 `LMO`를 선택한다. 링크는 열지 않는다. 알 수 없는 키와 null은 무시하며, 첨부를 해석할 수 없어도 본문을 요약으로 사용한다. 일반 카드는 제목이 없으면 요약을 표시하고 버튼 수를 덧붙인다. 선물은 17절을 따른다. `P.A`는 뷰에서 제외하고 `ChatLog`의 Debug 출력에서는 첨부 전체를 가린다. 카드 발신은 지원하지 않는다.

### 15.1 카드 첨부와 서명(2026-12-21)

[관찰] 공식 PC 앱에 로그인한 계정 하나에서 `pc/mitm/card_schema.py`로 채팅 로그 892건의 스키마만 조사했다. 값은 저장하지 않았다. 메시지 유형 22종, 카드 템플릿 10종을 확인했다. 방 유형은 `DirectChat`, `MultiChat`, `OD`, `OM`, `PlusChat`, `MemoChat`(나와의 채팅)이었다.

| 유형 | 경로 | 관찰한 키와 값의 형식 |
|---|---|---|
| 71 | `P` | `A, AD, ADULT, AI, BC, DID, FW, KV, LOCK, ME, PC, RF, SDID, SE, SIC, SID, SL, SNM, TP, VA, VENDOR, VI, VM, VW`. `TP`는 `Feed`, `List`, `Carousel` |
| 71 | `C` | `TI, HD, IMT, THL, THC, BUL, BUT, CIL, ITL, CTA, CTP, RK, LISTLAYOUT` |
| 71 | 최상위 `K` | 일부 카카오링크 카드에 `K{ai,ti}`가 있고 둘 다 숫자 다섯 자리의 문자열 |
| 72 알림톡 형식의 비즈니스 메시지 | 최상위 | `C, P, ka`. `ka`는 5자 문자열 |
| 72 | `P` | `TP="basic"`, `ADULT, AI, ALMH{T,BGC,TC}, DID, L, ME, PC, SDID, SE, SID, VENDOR`. `ALMH`는 머리말 문구와 색상, `VA`·`VI`는 `"11.0.0"`, `VM`·`VW`는 `"25.6.0"` |
| 72 | `C` | `BUL(BU{HL,SR,T,TP}, L{LAA,LAT,LMO,LPC})`, `THC`, `THL[]{TH{H,SC,THU,W}}`, `TI{FT,TD{D,T}}` |

[관찰] 71번 25건 모두 `P.A{version,code,createdAt}`이 있었다. `code`는 모두 32바이트를 Base64로 인코딩한 44자 문자열이었다. `version`은 오래된 두 건이 1, 나머지는 3이었다. 100번 `kakaomap`에도 `P.A`가 있었고 `version`은 2자 문자열이었다. 100번 `talk_vote`와 72번에는 `P.A`가 없었다.

[관찰] 2026-12-22 카카오 개발자 사이트의 예제 앱에서 공식 공유 기능으로 보낸 카드 8건을 받았다. 모두 71번이고 `P.A.version`은 3, `P.RF`는 `out-client`였다. 이 카드의 `K`는 `{ak,av,ti,lv}`로 위의 `{ai,ti}`와 달랐다. `P`에는 위 표에 없던 `L`, `LA`, `LI`, `SST`가 있었다.

| 보낸 템플릿 | `P.TP` | `C`의 구성 |
|---|---|---|
| 피드 | `Feed` | `THL`(사진 1~3장), `PR`(프로필), `TI`(제목·설명), `SO`, `BUL`(버튼) |
| 리스트 | `List` | `HD.TD.T`(머리말), `ITL[]`(항목별 `TD{T,D}`, `TH`, `L`), `BUL` |
| 위치 | `Feed` | 피드와 같고 한 버튼의 앱 링크가 `kakaotalk://map`, 웹 링크가 지도 주소 |
| 커머스 | `Commerce` | `THL`, `TI`, `CMC{T,RP,DP,DR,CU}`, `BUL` |
| 텍스트 | `Feed` | 사진 없이 `TI{TD.T, FT:true}`, `BUL` |

[관찰] `SO{LK,CM,SH}`는 좋아요·댓글·공유 수로 표시되는 정수다. 내용이 다른 예제 카드에 같은 값이 있었으므로 실제 집계가 아니라 만든 쪽이 넣은 값이다. [추정] `CMC`는 상품명 `T`, 정가 `RP`, 할인가 `DP`, 할인율 `DR`, 통화 단위 `CU`이고 `FT`는 전체 글 표시 여부다.

[관찰] 같은 날 본인 앱의 사용자 정의 템플릿을 JavaScript SDK로 공유해 받은 카드도 71번 `Feed`, `P.A.version=3`이었다. 앱·템플릿 설정과 대조해 다음을 확인했다.

- `K{ti,ai}`의 `ti`와 `P.SDID`는 템플릿 ID, `ai`는 앱 ID다. `P.SID`는 `capri_<앱 ID>`, `P.SNM`과 `P.SIC`는 앱 이름과 아이콘이다. 예제 앱의 카드에는 `ai` 대신 `ak,av,lv`가 있었다.
- 템플릿의 ‘전달 허용’을 끈 카드는 `P.FW=false`였다. 버튼 노출 대상 ‘둘 다’는 `BUL[].BU.SR="both"`였다.
- `P.SST.L`은 `apps.kakao.com/talk/message/block`으로 이어지는 수신자 전용 링크다. [추정] 해당 앱의 메시지를 차단하는 화면이다. 링크를 열어 보지는 않았다.
- 예제 카드의 `P.RF`는 `out-client`, 사용자 정의 템플릿은 `out-server`였다. 차이의 의미는 [미확인]이다.
- 템플릿의 사용자 인자 `${이름}`은 값으로 바뀐 채 `C`와 `P.ME`에 들어온다. 받은 첨부에서는 인자 이름을 볼 수 없었다.

[관찰] `K.ai`와 `K.ti`는 각각 카카오링크 앱 ID와 템플릿 ID다. [추정] 71번의 `P.A.code`는 길이로 보아 HMAC-SHA256 계열일 수 있다.

### 15.2 직접 작성한 카드 발신(2026-12-21)

[관찰] 자체 클라이언트에서 본인 1:1 방에 중립적인 내용의 `Feed` 카드로 `WRITE type=71`을 한 번 보냈다. 첨부는 `P{TP,ME,SNM,FW,AD}`, `C{TI{TD{T,D}}}`로 구성했고 `P.A`와 `K`는 없었다. 서버는 `status=-500`, `errMsg="공유 할 수 없는 메시지 입니다."`로 거절했다. README의 연구 범위에 따라 서명 위조나 추가 발신은 시도하지 않았다.

[추정] 서버가 카드 첨부를 검증해 과거 LOCO 봇이 보내던 임의 작성 카드를 더는 허용하지 않는 것으로 보인다. `P.A` 서명 검증이 유력하나 이 한 건으로 거절 원인을 특정할 수 없다.

## 16. 수정·모두에게서 삭제와 GETMSGS

### 16.1 발신과 수신

[관찰] `loco/vectors/winqt_edit_delete.json`의 45개 항목에는 LOCO 프레임 46개가 있다. NOTIREAD(39)와 SYNCMSG(40)가 한 `hex`에 이어졌다. 방을 다시 열 때 CHATONROOM의 `f`는 false였고 `a`·`w`는 없었다. 첫 SYNCMSG(38)는 NOTIREAD보다 앞섰다.

| 근거 | 메서드 | 본문과 처리 순서 |
|---|---|---|
| [관찰] | MODIFYMSG(48) | 요청 키 순서대로 `chatId` i64, `extra` 문자열 `"{}"`, 대상 `logId` i64, 새 본문 `msg` 문자열, 원래 `type` i32 1. 응답은 `chatId, logId, chatLog, modifiedChatLog, status`다. |
| [관찰] | SYNCMODMSG | `chatId, logId, chatLog, noSeen, modifiedChatLog, status`. 수정 전후 대상의 `logId`와 `msgId`는 같고 `revision`이 0에서 1로 올랐다. |
| [관찰] | GETMSGS(46·49) | 수정 푸시와 발신 성공 응답 각각의 직후에 `chatIds: [방 ID], logIds: [대상 ID]`를 보냈다. 두 배열 원소 모두 i64다. 응답은 수정된 전체 로그 한 건을 담은 `chatLogs` 배열과 `status`였다. |
| [관찰] | DELETEMSG(54) | `chatId` i64, 대상 `logId` i64 순서다. 응답은 `chatId, chatLog, status`로 바깥 `logId`가 없었다. |
| [관찰] | SYNCDLMSG | `chatId, logId, chatLog, noSeen, status`. 삭제 푸시와 발신 응답 뒤에는 GETMSGS가 없었다. |

[관찰] 수정·삭제의 `chatLog`는 각각 별도 ID를 가진 `type=0` 공지다. 바깥 `logId`가 있으면 공지 ID와 일치한다. 공지의 `message`는 JSON 문자열이며 그 안의 `logId`가 실제 대상이다. 수정은 `feedType=25, targetRevision=1, hidden=true`, 삭제는 `feedType=14, byHost=false, hidden=true`였다. 두 푸시의 `noSeen`은 false였다.

[관찰] 공지 ID는 다음 로그의 `prevId`와 DECUNREAD의 `watermark`에도 나타났다. SYNCMSG(53)의 `cnt=7`은 일반 메시지 네 건과 공지 세 건(수정 두 건·삭제 한 건)을 합친 값이다. 공지에 대한 별도 NOTIREAD는 없었다.

### 16.2 발신 조건과 캐시

[문서] [mooo의 그룹 수정·삭제 조사](../sources/mooo/research/bridge/GROUP-EDITS-DELETIONS.md#official-client-contract-macos-2680-static)에 따르면 수정은 `sendAt`부터 24시간 이내이며 삭제 기한은 계정 설정에 따른다. 삭제 오류 -210은 삭제할 수 없는 유형, -211은 이미 삭제됨, -212는 기한 만료다. 삭제된 로그의 유형에는 `0x4000` 비트가 붙는다. 이 제한과 오류는 위 Windows 벡터에서 직접 검증되지 않았다.

[추정] `--edit <chat_id> <log_id> <text>`와 `--delete <chat_id> <log_id>`는 최근 캐시에서 해당 방과 ID가 일치하는 본인 메시지만 허용한다. 수정은 전송 후 24시간 미만의 텍스트(1)와 첨부 전용이 아닌 답장(26)에 한한다. 공백뿐이거나 기존과 동일한 본문은 보내지 않는다. 답장도 원래 유형과 `extra="{}"`를 사용하며 Windows 표본은 유형 1뿐이다. 삭제 기한은 서버 판정에 맡긴다. 자동 재시도는 없다.

[추정] 수정 응답 후에는 항상, 수정 푸시 때는 방이 열려 있거나 대상이 이미 캐시에 있으면 GETMSGS를 보낸다. 여러 건은 대상마다 같은 방 ID를 반복한 병렬 배열로 요청한다. 응답의 `chatLogs`는 배열과 문서 형태를 받는다. 대상 ID와 방을 확인하고 더 큰 `revision`만 반영한다. 공지 ID는 위치와 건수에만 반영하고 일반 메시지로 표시하거나 인용하지 않는다. 모르는 `feedType`으로 대상의 상태를 변경하지 않는다.

[추정] 삭제 확인 시(이미 삭제된 -211 포함) 캐시의 대상에 삭제 비트를 설정하고 본문·첨부·인용 미리보기를 지운다. 뒤늦은 이력이나 수정 조회로 원문을 복원하지 않으며 답장과 공유를 차단한다. 수신기는 수정 시 `[edited rN] 본문`, 삭제 시 `[deleted 대상ID]`를 표시한다.

## 17. 수신 첨부와 선물 카드

[관찰] 아래 표는 `chatLog.attachment` JSON과 로그 유형 기준이다. 근거는 `loco/vectors/` 아래 파일과 주석 키, 10.2.1절의 로컬 `inspect` 결과와 15.1절의 스키마 조사다.

| 유형 | 수신 내용 | 근거 |
|---|---|---|
| 1 링크·미니 | 링크는 `urls[]`만 있고 미리보기는 없다. `emojis.total_len`은 본문의 UTF-16 길이, `total_item`은 출현 횟수다. `items[]`의 `id`별로 자리표시자 길이 `len`과 1부터 세는 출현 순번 배열 `at`가 있다. | `winqt_types_received.json` notes.link, notes.mini_emoticon |
| 1 텍스트 | 본문 내 이모티콘 위치를 담은 `emojis{items[]{id,at[],len},total_item,total_len}`과 불리언 `richList`가 있을 수 있다. 서식은 `richText`, 가릴 범위는 `spoilers`에 담는다. | 15.1절 스키마 조사, [10.2.1절](#1021-텍스트-서식과-전체보기) |
| 1·2 공유 | 최상위 `f=true`로 표시한다. 사진(2)은 `k, url, thumbnailUrl, expire, rsc, hfac, rt`를 담는다. | `winqt_forward.json` notes.forward, notes.forward_photo |
| 3 동영상 | 일반본 `tk,url,s,w,h,d,cs`와 고화질본 `tkh,urlh,sh,wh,hh,dh,csh`가 함께 왔다. 길이는 초 단위다. | `winqt_types_received.json` notes.video |
| 5 음성 | `k`는 m4a, `d`는 밀리초(표본 1536), `s`는 바이트다. 수신 직후 GETTRAILER를 보냈다. | `winqt_types_received.json` notes.audio |
| 4 연락처·18 파일 | 두 유형 모두 `k,name,url,expire,rsc,hfac,rt`가 있다. 연락처는 vcard, 파일은 `size,s,cs`(SHA-1 40자리)가 추가됐다. 두 건 모두 자동으로 받지 않았다. | `winqt_types_received.json` notes.contact, notes.file |
| 17 프로필 | `userId,nickName,statusMessage,profileImageUrl,fullProfileImageUrl`과 민감한 `accessPermit`이 있다. | `winqt_types_received.json` notes.profile |
| 26 답장 | `src_spoilers` 배열이 있을 수 있다. | 15.1절 스키마 조사 |
| 27 묶음 사진 | `kl,hl,wl,mtl,sl,cmtl,imageUrls,thumbnailUrls,thumbnailHeights,thumbnailWidths,rscl,hfacl,rtl`의 같은 인덱스가 사진 한 장이다. `expire,ctMeta`는 공통이다. | `winqt_types_received.json` notes.multiphoto |
| 100 지도 | `TID=kakaomap2` 표본은 `C.TXT-t1.txt`에 주소, `C.Button.buttons[].link`에 `SCHA,SCHI,WEBMO,WEBPC`를 담았다. `L`은 배치 트리다. | `winqt_types_received.json` notes.location |
| 71 선물 | `P.SID=gift`, `P.FW=false`다. `C.HD.TD.T`는 머리말, `C.IMT.TD.T/D`는 상품명·브랜드, `C.IMT.THU`는 상품 이미지다. `C.BUL[].BU.SR=receiver`는 수신자 전용이다. | `winqt_cards.json` notes.gift, notes.card_fields_seen |
| 71 카드 | `P.TP`는 `Feed`·`List`·`Carousel`이다. 25건 모두 `P.A`가 있었다. | 15.1절 스키마 조사 |
| 72 알림톡 형식 | 최상위 키는 `C, P, ka`다. `P.TP="basic"`이고 `P.A`는 없었다. | 15.1절 스키마 조사 |
| 96 톡캘린더 일정 | `scheduleId, title, eventAt, alarmAt, subtype, version{and,ios,mac,win}, os[]{t,tt,loc,stAt,edAt,alAt,dr,url}` | 15.1절 스키마 조사 |
| 16385·16386·16409 | 기존 16385 외에 `16386 = 0x4000 + 2`(사진), `16409 = 0x4000 + 25`도 확인했다. 두 유형의 로그에는 `lastFeedId`가 추가로 있었다. | 15.1절 스키마 조사 |

[추정] `0x4000`은 삭제되거나 가려진 로그를 표시하고 하위 비트는 원래 메시지 유형을 나타낸다.

[추정] 표시할 때 묶음 사진은 존재하는 배열 중 가장 짧은 길이까지만 묶고 길이 차이를 알린다. 지도는 플랫폼별 첫 링크를 보존한다. URL은 호스트와 경로만 표시하고 선물 식별자와 프로필 허용값은 출력하지 않는다(`winqt_types_received.json` notes.multiphoto, notes.location, notes.profile, `winqt_cards.json` notes.gift).

## 18. 사진·파일 발신

- [관찰] 사진 한 장은 SHIP `{c,cs,e,s,t:2}` → HTTP 준비·업로드 → WRITEMEDIA `{chatId,extra,msg,msgId,photo,scope,type:2}` 순이다. `photo`는 `{height,hfac,resource,resourceType,width}` 문서다. 전체 프레임은 없어 필드와 순서만 대조했다(`winqt_upload.json` notes.single_photo).

- [관찰] 묶음 사진은 MSHIP `{c,csl,el,sl,t:27}` → `rd=true`와 빈 배열들 → 사진별 HTTP prepare·offset-up → WRITEMEDIA → NOTIREAD → 사진별 GETTRAILER 순이다. `csl,el,sl`은 각각 SHA-1 문자열, 확장자, 바이트 수(i32) 배열이다. WRITEMEDIA 키는 `chatId,extra,msg,msgId,photos,scope,type` 순이며 각 사진은 `height,hfac,resource,resourceType="vk",width` 순이다. GETTRAILER 순서는 메모에만 있다(`winqt_media_send.json` notes.mship, http.multiphoto, 프레임 92~94).
- [관찰] 파일은 SHIP `{c,cs,e,s,t:18}` → `rd=true` → HTTP 준비·업로드 → WRITEMEDIA → NOTIREAD까지 관찰했다. WRITEMEDIA 키는 `chatId,extra,file,msg,msgId,scope,type` 순이고 `file`은 `hfac,name,resource,resourceType="vk"` 순이다(`winqt_media_send.json` notes.file_send, 프레임 99~101).
- [관찰] 두 WRITEMEDIA 모두 `chatId`는 i64, `extra`와 `msg`는 빈 문자열, `scope`는 1이다. `msgId`는 i32로 813427151 → 813427152였다(`winqt_media_send.json` notes.mship, notes.file_send, notes.counter, 요청 93·100).

### 18.1. HTTP 전송과 업로드 결과 연결

- [관찰] talk-pilsner는 HTTP/2, Kage 업로드는 HTTP/1.1이다. 일반 헤더는 `accept: */*`, 본문이 있으면 `content-type`, `authorization: <access_token>-<duuid>`, `talk-agent: win_qt/<appVer>`, `talk-language: ko`, 본문이 있으면 `content-length` 순이다. rx/do는 본문이 비어 있다. User-Agent와 Accept-Encoding은 없었다(`winqt_upload.json` pilsner_headers, upload).
- [관찰] 2026-12-21 공식 win_qt는 세션 내내 talk-pilsner HTTP/2 연결 하나로 이모티콘·채팅 로그 메타 조회와 prepare 등을 처리했다. Kage 업로드와 WRITEMEDIA 이후에도 연결을 유지했다. 같은 파일로 Rust 클라이언트는 prepare 응답(200) 직후 연결을 닫았고 Kage에서 404 `{"msg":"Not found upload ready key."}`를 받았다.
- [관찰] Rust에서도 연결을 유지한 뒤 같은 404가 재현됐다. 비교 조건과 미해결 사항은 [GAPS §2의 Kage 업로드 404](GAPS.ko.md#kage-업로드-404)에 정리했다.
- Rust 세션도 talk-pilsner와 talkboard에 호스트별로 HTTP/2 연결 하나를 필요할 때 열고 스트림 1, 3, 5, …로 재사용한다. prepare → Kage 업로드 → WRITEMEDIA → NOTIREAD 이후에도 유지하며 세션 종료 시 닫는다. [추정] 기본적으로 마지막 사용 후 5분이 넘으면 다음 요청 때 연결을 교체한다. 인증서 상태를 조회한 연결과 열린 스트림이 있는 연결은 이 시간 제한에서 제외한다. katalk 토큰 갱신과 Kage 업로드는 기존대로 요청마다 HTTP/1.1 연결을 연다.
- [추정] 구현은 두 HTTP/2 호스트에 ALPN `h2`만 제시하고 협상 실패 시 중단한다. SETTINGS는 `ENABLE_PUSH=0` 외 기본값, 의사 헤더 순서는 `:method, :scheme, :authority, :path`로 정했다. 프록시 기록으로 공식 설정과 순서를 확인할 수 없다(`winqt_upload.json` notes.unknown).
- [관찰] `rd=true` 뒤 파일별로 POST `/messaging/files/v1/prepare`에 공백 없는 JSON `{chatId,extension,mediaType,size}`를 보낸다. 사진은 `image`, 파일은 `file`이다. 반환된 서명 URL을 그대로 써서 Kage에 POST한다. 헤더는 Host, Accept, Content-Length, Content-Type 순이다. multipart 경계는 하이픈 24개와 영숫자 22개이며 `offset=0` 뒤에 `file_1`을 넣는다. 업로드 파일명은 영숫자 12자와 확장자로 만든다(`winqt_upload.json` prepare, upload).
- [관찰] 업로드 응답은 `msg="ok"`와 `info[]`다. WRITEMEDIA의 `hfac`는 prepare의 `uploadKey`이고 `resource`, `resourceType`도 prepare 값을 쓴다. 파일의 `name`은 원래 파일명이다(`winqt_upload.json` notes.order, notes.writemedia_link, `winqt_media_send.json` 요청 100).
- [관찰] 공식 win_qt는 SHIP·MSHIP 전에 입력 중 표시(ACTION)를 보내지 않았다. Rust도 ACTION을 생략하고 선택 대기와 발신 제한은 유지한다. 입력 순서대로 준비와 업로드를 한 쌍씩 마치고 WRITEMEDIA 한 건의 응답을 확인한 뒤 NOTIREAD를 보낸다. `live`의 `--send-photo <path>`는 반복할 수 있고 `--send-file <path>`는 파일 하나만 받는다. 두 모드 모두 `KAKAOLAB_CHAT_ID`로 지정한 방만 사용한다.

### 18.2. 로그인 직후 talk-pilsner 상태 조회와 이벤트 수신

- [관찰] 공식 win_qt 26.11.0의 8개 세션에서 로그인 직후 GET `/zert/cert/v1/status/by-session`과 GET `/listen`을 순서대로 보냈다. 이후 `/listen`을 열어 둔 HTTP/2 연결의 다른 스트림으로 `/messaging/files/v1/prepare`를 보냈다(`loco/vectors/winqt_pilsner_session.json`의 `_comment`, `zert_status`, `listen`).
- [관찰] 상태 조회의 일반 헤더 순서는 `accept: */*`, `authorization`, `talk-agent`, `talk-language`다. HTTP 200 응답은 `{"certificateStatus":"NONE","interval":1800,"status":0}`이었다. `/listen`은 `accept` 바로 뒤에 `talk-last-subscribed: 0`을 추가했다.
- [관찰] `/listen`의 HTTP 200 응답 본문은 `application/octet-stream`이다. 빅엔디언 u32 길이 N과 N바이트 protobuf가 반복된다. 필드 1은 토픽 문자열, 2는 콘텐츠 유형, 3은 페이로드 바이트, 4는 본인 userId(varint)다. 첫 토픽은 `gateway/Hello`, 콘텐츠 유형은 `application/json`이었다(같은 벡터의 `listen.first_frame_hex`, `frame_field_shapes`, `notes`).
- [추정] 이후의 `gateway/Pong`은 같은 연결의 GET `/ping`에 대한 응답일 수 있다.
- [미확인] `talk-last-subscribed`의 의미, 상태 재조회 주기와 업로드 키 등록에 두 GET이 필요한지는 확인되지 않았다. Rust의 두 실험 옵션은 기본으로 꺼져 있다. 상태는 한 번만 조회하며 종료된 스트림은 다시 열지 않는다.

## 19. 미니 이모티콘 반응

[관찰] Windows는 talk-pilsner에 본문이 빈 POST `/emoticon/chat/rx/do`를 보냈다. mooo 문서의 `/messaging/chats/{chatId}/bubble/reactions`와 경로가 다르다. 쿼리는 `chatId,logId,revision,add 또는 remove,tag` 순이다. 추가는 현재 Unix 초, `2:<itemId>`, `{"chatId":<c>,"objectCode":"<itemId>"}`를 쓴다. 취소는 revision 0과 같은 항목 값, `{"chatId":<c>}`를 쓴다. 퍼센트 인코딩은 소문자다. 헤더는 `accept,authorization,talk-agent,talk-language`다(`winqt_media_send.json` http.reaction_add, http.reaction_remove, notes.reaction_push).

[관찰] CHGLOGMETA의 `type=2`에서 방·로그별 `revision`은 i64다. `content.rx[]`의 `k,o,c,a.ko`는 종류·항목 ID·개수·한국어 설명이다. 상대 변경은 `extra=null`, 본인 변경은 `extra` JSON의 `myRx:[{k,o}]`였다. 취소 표본은 `rx=[]`, 본인 취소는 `myRx=[]`였다(`winqt_media_send.json` notes.reaction_push, CHGLOGMETA 4건).

[추정] 최근 로그에 있는 대상만 반응을 저장한다. 메시지 수정과 반응의 리비전은 별도로 비교한다. 상대가 변경해 `extra=null`이면 기존 본인 선택을 유지하고 `myRx=[]`이면 지운다(`winqt_media_send.json` notes.reaction_push).

## 20. 파일 공지

[관찰] Kage 파일 업로드 → talkboard의 POST `/talkboard/api/chats/<c>/bubble-notices/<logId>` → GET `/talkboard/api/chats/<c>/notices?revision=<r>`가 기록됐다(`winqt_media_send.json` http.notice_file).

[관찰] 등록 후 FEED의 `chatLog.type=0`과 `message` JSON의 `feedType=29,link.WEB`가 왔다. 이어 CHGMOMETAS의 `userId,chatId,metas[]`에서 각 항목은 `br,ct,t,ur`를 담았다. `t=1`의 `ct` JSON은 `type="FILE",notice=true`이고 이 표본에서 `br=ur=ct.revision`이었다(`winqt_media_send.json` notes.notice_push, FEED·CHGMOMETAS 프레임).

## 21. 필요할 때만 토큰 갱신

[관찰] 자동 로그인 후 2시간 30분까지 HTTP 200, 2시간 40분 무렵 첫 401이 왔다. 600초 간격의 talk-pilsner 호출이 거절되자 갱신하고 같은 초에 재시도했다. 선제 갱신과 `expires_in`은 보이지 않았다. 기존 LOCO는 재접속이나 LOGINLIST 없이 PING과 메시지를 계속 처리했다(`winqt_token_renew.json` notes.lifetime, notes.trigger, notes.loco).

[관찰] POST `https://katalk.kakao.com/win_qt/account/renew_token.json`의 Authorization은 만료된 현재 값으로 만든 `<access_token>-<duuid>`였다. 폼은 `grant_type=refresh_token&refresh_token=<인코딩한 값>`이다. 응답은 `status=0`, `token_type=bearer`와 새 access_token·refresh_token을 담았다. refresh_token도 바뀌었다(`winqt_token_renew.json` notes.request, notes.response).

[추정] 세션 파일의 `refresh_token`은 선택 항목이다. 갱신 시 `oauth_token`과 `refresh_token`을 같은 임시 파일(0600)에 쓰고 fsync·rename한 뒤 사용한다. `live --renew`는 갱신과 저장만 한다. HTTP 401을 받은 호출자는 `Session::renew_token()`을 쓸 수 있다. 구형 클라이언트를 참고해 LOGINLIST의 −950을 만료로 가정하고 갱신 후 CHECKIN부터 한 번만 다시 시도한다. Windows 실서버에서는 이 경로를 확인하지 못했다(`winqt_token_renew.json` notes.implication, notes.loco).

## 22. 채팅봇

[관찰] 1:1 방에서 CHGMETA의 `meta.type=21`과 `revision,authorId`가 왔다. `content`의 `bots[]`는 봇 프로필 `pid`와 추가한 사람 `uid`를 담고 삭제 후 빈 배열이 됐다. FEED의 `feedType=23`에서 `eventType=1/2`는 추가/삭제이며 `bot,eventUser`에 각각 `userId,nickName`이 있다. 방 종류는 그대로였다(`winqt_bot.json` notes.bot_add, notes.bot_remove, notes.not_group).

[관찰] 환영 MSG는 `referer=5`, 첨부 최상위 `"bot":"cb"`, 카드 유형 71과 `P.SID=chatbot`으로 왔다(`winqt_bot.json` notes.bot_message).

[추정] 방별로 최신 리비전의 봇 목록을 일반 멤버와 분리해 저장한다. 공식 앱은 추가 시 MEMBER를 두 번 보냈다. 구현은 추가 FEED에서 한 번만 `{chatId,memberIds:[봇 ID(i32)]}`를 조회한다(`winqt_bot.json` notes.bot_add, 요청 120·121).

[관찰] 자체 봇의 `!send`는 봇 표식을 항상 `msg` 끝에 붙인다. 앞에 붙이면 `extra`의 서식과 스포일러의 시작 위치가 어긋난다(10.2.1절).

## 23. 투표 카드와 공지

[관찰] 유형 100의 `P.SID=talk_vote`, `TID=voteactive_text_01` 카드에서 `C.hd.txt`는 제목, `setting_01.txt`는 복수선택 안내다. `option_rank_NN.txt`와 `option_txt_NN.txt`가 번호와 항목이다. 동시에 CHGMOMETAS의 `t=1`에서 `ct.type=POLL, notice=true, subject, closed_at`과 FEED 29의 공지 링크를 확인했다(`winqt_poll.json` notes.poll_card, notes.poll_meta).

[추정] `voteactive_*` 카드는 슬롯 번호순으로 빈 항목을 건너뛴다. 공지에는 제목과 마감 시각을 표시한다. 투표 참여는 웹 기능으로 구현 범위에서 제외한다(`winqt_poll.json` http.auth, http.vote).

### 23.1 톡보드 게시물과 공지 해제

[관찰] PC는 katalk GET `/win_qt/account/login_token.json`과 accounts 웹 로그인 리디렉션을 거쳐 `talkboard.kakao.com`에서 공지를 편집했다. POST `/web/chats/{chatId}/posts`의 본문은 아래 형태였다. 응답에는 `id`(16진수 24자리)와 `code`가 왔다.

```text
{title, body:{type:"doc", content:[{type:"paragraph", attrs:{indent},
  content:[{type:"text", marks:[{type:"bold"}], text}]}]}, components:[], notice:true}
```

[관찰] 등록 후 FEED 29의 `link.WEB`가 톡보드 게시물 보기 주소를 가리켰다. 뒤이어 CHGMOMETAS `t=1`의 `ct` JSON에 `id, owner_id, type, created_at, revision, notice, notice_setter_id, json_content` 등이 왔다. 글(`TEXT`)에는 `content`, 투표(`POLL`)에는 `subject`가 있었다. 파일 공지는 20절을 참조한다.

[관찰] 같은 방에서 DELETE `/web/chats/{chatId}/notices/{postId}`로 공지를 해제하자 CHGMOMETAS `t=1`에 남은 최상단 공지가 왔다. DELETE `/web/chats/{chatId}/posts/{postId}`로 게시물 자체를 지웠을 때는 LOCO 푸시가 없었다. PC는 talk-pilsner GET `/talkboard/api/chats/{id}/notices?revision=`으로 `{chatId,updateRevision,badgeRevision,pins[{pinId,type,content[],webLink}],code}`도 받았다.

### 23.2 오픈채팅 일정

[관찰] 오픈채팅 일정은 `open.kakao.com`의 moim API를 썼다. 목록은 GET `/moim/chats/{chatId}/posts?type=&link_id=`, 생성은 POST `/moim/chats/{chatId}/posts`, 삭제는 DELETE `/moim/posts/{postId}?link_id=`였다. 생성 폼(`application/x-www-form-urlencoded`)에는 `object_type, schedule_content`(JSON), `notice, from_chatlog, link_id`가 있었다. 응답 JSON의 `schedule`에는 `id, subject, start_at, end_at, all_day, alarm_at, ask_attend, attendees_count, absentees_count, post_id, permission, created_at`이 왔다.

[관찰] 생성·삭제 뒤 서버가 작성자를 일정 생성자로 표시한 MSG 96을 보냈다. 본문은 각각 ‘[일정] 제목’, ‘[일정 취소] 제목’이고 첨부는 `{os[{st,tt,stAt,edAt,alAt,t}],subtype,title,scheduleId,eventAt,alarmAt,version{and,ios,mac,win}}`이었다. PC의 WRITE는 없었다.

## 24. 오픈채팅

[관찰] 그룹 생성 CREATELINK(`lt=2`)의 응답은 `ol.li`(링크 ID, i64), `ol.lu`(초대 주소), `ol.olu`(방장), `chatRoom.chatId`, `chatRoom.type="OM"`을 담았다. MCHATLOGS(`sinces=[0]`)로 방장의 입장 공지를 받은 뒤 CHATONROOM을 보냈다. UPDATELINK는 참여 코드 `pc`를 포함한 설정 전체를 보내고 갱신된 `ol`을 받았다(`winqt_openchat.json` notes.create, notes.update).

[관찰] 오픈채팅 `userId`는 (계정, 링크)별이다. 같은 상대가 그룹과 1:1에서 서로 다른 ID로 보였다. 한 링크에서는 퇴장·재입장, 내보내기·해제, 프로필 변경 후에도 ID가 유지됐다. PC 본인은 실제 ID로 보였고 과거 공지에도 현재 닉네임이 표시됐다(`winqt_openchat2.json` notes.open_id_scope, `winqt_openchat.json` notes.display).

[관찰] `ptp`는 1 카카오톡 프로필, 2 방 전용 닉네임, 16 재사용 가능한 오픈프로필이다. 16의 MEMBER·`olu`에 프로필 자체의 링크 ID `pli`가 올 수 있다(`winqt_openchat2.json` notes.ptp). `mt`는 1 방장(`olu.lmt=1`), 2 일반 멤버, 4 부방장이다. 퇴장 후 재입장하면 부방장 권한이 사라졌다(`winqt_openchat.json` notes.member_type).

[관찰] 2026-12-22에는 본인 계정 두 개로 [자체 Rust 클라이언트의 동작](LIVE_TESTS.ko.md#2-실행-기록)을 확인했다. 관리 명령을 보낸 PC 계정이 방장이었고 상대 계정은 오픈프로필로 참여했다.

| 동작 | [관찰] 요청·응답과 푸시 | 근거 |
|---|---|---|
| 방 열기 | CHATONROOM은 `chatId:i64, opt:i32, token:i32` 순서다. 응답은 `t="OM"`이며 두 요청에서 `opt=token=o`였다. 설정 변경 후 `otk`만 달라졌다. | `winqt_openchat.json` notes.create, notes.update, 패킷 30·51 |
| 입장·퇴장 | NEWMEM의 `chatLog.type=0`, JSON `feedType=4`의 `members[]`에 `userId,nickName`이 왔다. 직후 MEMBER의 `memberIds`에 i64 ID를 보내 `nickName,mt,ptp`를 받았다. DELMEM은 `feedType=2, member`였다. | `winqt_openchat.json` notes.join, notes.leave |
| 송수신 | 일반 WRITE 요청에는 링크 ID가 없고 응답에는 `authorNickname`이 있다. NOTIREAD 순서는 `chatId:i64, li:i32, notiRead:true, watermark:i64`다. MSG에 `authorNickname, notiRead, li:i64`가 왔다. | `winqt_openchat.json` notes.write |
| 부방장 지정·해제 | SETMEMTYPE(`c,li,mids:[상대 ID],mts:[4]`) 응답에 `feedType=11, member`와 `mids,mts,pvs`가 왔다. 자체 클라이언트에서도 지정·해제와 재입장 후 재지정을 확인했다. 푸시의 `members[]`에는 `mt,nickName,userId`가 있었다. | `winqt_openchat.json` notes.sub_host, 실서버 15·17번 |
| 내보내기·해제 | KICKMEM(`c,li,mid,r=false`) 응답에 `chatId,kid`와 `feedType=6, member`가 왔다. 재입장이 막혔고 KLDELITEM(`c,kid,li`)으로 해제 후 다시 입장했다. 자체 클라이언트에서도 두 요청이 수락됐다. `kid`는 해당 방의 상대 `userId`와 같았고 내보내기·재입장 푸시는 각각 `feedType=6`과 `feedType=4`였다. | `winqt_openchat.json` notes.kick, notes.unblock, 실서버 16번 |

[추정] 구현은 방별로 종류·링크 ID·멤버를 저장하고 표시할 때 ID로 닉네임을 찾는다. NEWMEM마다 새 ID를 한 번만 조회하며 MEMBER 원소가 i32 범위를 벗어나면 i64를 쓴다. SYNCACTION은 입력 표시로만 쓴다(`winqt_openchat.json` notes.join, notes.display, notes.write, `winqt_bot.json` notes.bot_add).

[추정] OM의 `opt`는 명시값이 없으면 방 토큰을 쓴다. 첫 표본의 두 번의 방 열기 직후에는 SYNCMSG가 없었지만 두 번째 표본에서는 대화 중 SYNCMSG가 보인다. 구현은 아직 OM 자동 동기화 타이머를 시작하지 않는다(`winqt_openchat.json` notes.create, notes.write, `winqt_openchat2.json` 요청 58·63·70·74·80).

### 24.1 입력 중 표시·멘션·댓글

- [관찰] ACTION은 입력 중 표시다. 입력란에 글이 있는 동안 약 7초 간격으로 반복됐고 WRITE 한 건에 다섯 번 나갔다. WRITE의 필수 단계가 아니다. 일반 1:1은 `chatId:i64,type:1`, OM은 그 사이에 `linkId:i32`를 넣었다. 상대는 SYNCACTION `userId,chatId,type:1,logId`를 받았다(`winqt_openchat2.json` notes.action_typing).
- [관찰] MSG의 `attachment.mentions[]`는 `user_id,at,len`이다. `at`은 본문에서 멘션이 나타난 순번 배열(1부터), `len`은 닉네임 문자 수다. WRITE는 `@닉네임 ` 뒤에 입력한 공백까지 보존한다. `extra`는 공백 없는 JSON 문자열 `{"mentions":[{"at":[1],"len":4,"user_id":7777777777777777777}]}`이었다(`winqt_openchat2.json` notes.mention_recv, notes.mention_send).
- [관찰] 자체 클라이언트의 `send_raw`로 `type=1`, `extra.mentions=[{at:[1],len:2,user_id:<오픈채팅 userId>}]`를 보내자 서버가 수락했고 상대에게 알림이 갔다. 이 방의 `userId`는 상대의 일반 계정 ID보다 큰 별도 값이었다(실서버 18번).
- [관찰] `scope=1`은 일반 전송이다. 댓글 WRITE는 `chatId,extra,msg,msgId` 다음에 댓글 전용이면 `noSeen:true,scope:2`, 방에도 보내면 `scope:3`을 넣고 `threadId:i64,type:1`로 끝난다. `threadId`는 부모 로그 ID다. 두 댓글 중 3에만 NOTIREAD가 뒤따랐다. 수신 `chatLog`에는 `scope,threadId`와 같은 값을 담은 `supplement` JSON 문자열도 있다. 휴대전화의 오픈채팅 답장은 3이었다. 일반 1:1 인용 답장은 26번의 `src_logId`를 쓴다(`winqt_openchat2.json` notes.thread).
- [관찰] 자체 클라이언트가 받은 상대의 `scope=3` 메시지도 `threadId`가 본인 메시지를 가리키는 댓글이었다. 멤버 등급에 따른 차이가 아니었다(실서버 22번).

### 24.2 가리기·프로필·1:1 오픈채팅

- [관찰] 방장의 REWRITES는 `chatId,chatLogInfos,linkId` 순서다. `chatLogInfos`는 `[{"logId":4000038896109541377,"type":25}]` 형태의 JSON 문자열이다(UI 최대 30건). 응답 공지의 `feedType=26,coverType="openchat_blind",hidden=false`에서 `chatLogInfos`는 배열이고 `logId`는 대상 ID다. 원문은 남고 화면에서 가린다. 신고는 실행하지 않았다(`winqt_openchat2.json` notes.hide).
- [관찰] 프로필 변경은 별도 공지 없이 SYNCLINKPF `{c,li,olu,directChat:null}`로 왔다. `olu`의 `userId,ptp,lmt,nn,pi,fpi,opi,opt,pli?,pv` 중 `nn`은 현재 닉네임, `lmt`는 멤버 등급이다(`winqt_openchat2.json` notes.profile_change, notes.ptp).
- [관찰] 오픈프로필의 1:1 채팅에서 JOININFO `{li:pli}` 응답은 `ol`(`lt=1,olu,oc.t=1,oc.co.desc,op.desc,op.tags`)과 `mcnt,rt,rc,uechk`를 담았다. JOINLINK `{li:pli,ptp:1}` 응답은 새 방 ID `c`, `ol`, 본인 `olu`, `chatRoom`의 `chatId,members,activeMemberIds,watermarks`와 입장 로그였다(`winqt_openchat2.json` notes.open_direct).
- [관찰] MEMBER 다음 CHATONROOM은 `opt=token=chatRoom.o`, 응답은 `t="OD"`였다. 이 응답에는 `li`가 없다. JOINLINK의 `ol.li`, NOTIREAD 요청과 SYNCMSG 응답, MSG의 `li`는 프로필 `pli`와 같다. NOTIREAD 요청의 `li`는 i32다. 첫 SYNCMSG의 `cur=0`은 i32였고 PC는 같은 요청을 두 번 보냈다(`winqt_openchat2.json` notes.open_direct, 패킷 87~93).
- [추정] OD의 입력 표시도 OM처럼 ACTION에 `linkId=pli`를 넣는다. OD 발신 ACTION 표본은 없다. 구현은 같은 SYNCMSG를 한 번만 보낸다(`winqt_openchat2.json` notes.action_typing, notes.open_direct).

### 24.3 반응과 HTTP

- [관찰] OM의 CHGLOGMETA에는 `linkId`가 있고 `content.rx[]`는 반응별 집계만 담는다. `rx=[]`는 반응 없음이다. 상대 변경의 `extra=null`에는 본인 선택 정보가 없어 기존 `myRx`를 유지한다(`winqt_openchat2.json` notes.reaction_open).
- [관찰] PC는 talk-pilsner GET `/emoticon/chat/rx/log-extras?chatId&logIds&linkId`로 로그별 `extra.myRx,revision`을 조회했다. GET `/messaging/chats/{chatId}/chat-log/meta`와 그 하위 `/sync-meta?cur&max&cnt`는 `content[]`에 `logId,type,chatId,content,revision,linkId`를 담고 `last,size`를 반환했다(`winqt_openchat2.json` http.rx_log_extras, http.chat_log_meta).
- [관찰] PC의 talk-pilsner POST `/s2event/publish`는 `common.action=client_log_talk_pc`, `from,props`를 전송했고 응답에는 `status=200,result.successCount`가 있었다. 사용 통계 전송은 기록만 했고 구현하지 않았다(`winqt_openchat2.json` http.telemetry).

### 24.4 방장 위임과 설정 변경

- [관찰] 모바일에서 방장을 바꾸자 PC는 SYNCLINKUP `{ol}` 두 건(이전 방장)과 SYNCMEMT `{chatLog,li,c,mids,mts,pvs,otk}`를 차례로 받았다. `feedType=15`의 `newHost,prevHost`는 각각 `userId,nickName`을 담았다. `mids=[새 방장,이전 방장]`과 `mts=[1,2]`를 같은 위치끼리 짝짓는다. 직후 INFOLINK `{lis:[li:i32]}` 한 번으로 받은 `ols[].olu`는 새 방장이었고 일반 멤버에게는 `pc`가 없었다(`winqt_openchat3.json` notes.host_transfer). 자체 데몬이 오프라인일 때 모바일에서 위임한 경우에도 재접속 후 방 이력에서 같은 형식의 `feedType=15`를 확인했다(실서버 19번).
- [관찰] SYNCMEMT는 SETMEMTYPE에 대응하는 푸시다. 부방장 지정은 `feedType=11, mts=[4]`, 해제는 `12, [2]`였다. 모바일 UI는 방장 변경 후 24시간 이내 재변경을 막았다. PC에서 해당 요청이나 상태 코드는 확인할 수 없었다(`winqt_openchat3.json` notes.syncmemt, notes.host_cooldown).
- [관찰] LNKUPDATED의 `ol`에 방 이름 `ln`, 소개 `desc`, 선택 필드 `omt.tags[]`의 `{t:1,c:문구}`가 왔다. `ml`은 INFOLINK·LNKUPDATED에서 빠지고 JOININFO에서는 보였다. 운영진 전용 발언을 켰을 때 FEED의 `feedType=27,eventType=2,authorId=0,li=null`도 관찰했다(`winqt_openchat3.json` notes.lnkupdated, notes.join_kicked).
- [관찰] 모바일에서 운영진(관리자) 전용 발언을 껐다가 다시 켰다. FEED(`feedType=27,authorId=0`)의 `eventType`은 끄기 1, 켜기 2였다. 매번 SYNCLINKUP `{ol}`이 뒤따랐다. 이전에 켜진 상태에서 받은 LNKUPDATED의 `ol`과 키 구성이 같았고 값이 달랐던 `vt,pa,ml,omt` 중 이 설정을 나타내는 필드는 식별하지 못했다(실서버 20번).
- [미확인] 모바일 앱의 변경 요청과 `ol`에서 이 설정을 읽는 방법은 확인하지 못했다. 아래 PC 발신에서는 `linkWritable`로 구분했다.
- [관찰] 부방장과 일반 멤버의 텍스트는 MSG `{chatId,logId,authorNickname,chatLog:{type:1,scope:1,attachment:"{}",…},noSeen,notiRead,li}` 형식이었다. 등급 필드는 없었고 운영진 전용 발언을 켜거나 꺼도 형식은 같았다(실서버 21번).
- [추정] 공식 앱은 MEMBER 응답과 SETMEMTYPE·SYNCMEMT로 갱신한 멤버 목록의 `mt`로 방장·부방장 배지를 표시한다.

[관찰] PC에서 방장 계정으로 관리 화면을 열면 GET `open.kakao.com/c/link/settings?linkId=`로 참여 조건과 카테고리를 조회했다. 옵션을 하나씩 바꿔도 매번 UPDATELINK에 `ac, categoryId, desc, disabledAutoHide, disabledStaffAllMention, friendsNicknameDuplicable, guestUrlAccess, gvr, li, linkWritable, lip, ln, ml, pc, sc`를 모두 보냈다([실서버 23번](LIVE_TESTS.ko.md#2-실행-기록)).

| PC 설정 | [관찰] UPDATELINK와 화면의 대응 |
|---|---|
| 관리자만 말하기 | 켜면 `linkWritable=false`. 멤버가 받은 [FEED 27](#244-방장-위임과-설정-변경)의 `eventType`은 켜기 2, 끄기 1이다. |
| 멤버 보이스룸 개설 허용 | `gvr`. 관리자만 말하기를 켜면 이 옵션을 바꿀 수 없었다. |
| 전체 멘션은 방장만 | 켜면 `disabledStaffAllMention=true` |
| 신고 메시지 가리기 | 켜면 `disabledAutoHide=false` |
| 카테고리 | `categoryId`는 일상 3, 취미 10 |
| 이름·소개 | 각각 `ln`·`desc` |

[미확인] `ac`와 `guestUrlAccess`의 의미는 확인하지 못했다. 참여 프로필은 방을 만든 뒤에는 조회만 가능했다.

### 24.5 내보내기·재입장·나가기

- [관찰] 내보내진 본인은 KICKED `{chatId,chatLog}`를 받았다. `feedType=6`의 `member`가 본인이며 `li,status`는 없다. PC는 즉시 응답을 보내지 않고 입력을 막았다(`winqt_openchat3.json` notes.kicked).
- [관찰] 웹 초대 코드 조회는 JOININFO `{ei:코드,params:"l=<코드>&r=EW"}`였다. 내보내기 상태에서는 `-810`, 해제 후에는 `ol,mcnt,rt,rc,uechk,category`가 왔다. 이전 방의 CHATONROOM은 `-815`(멤버 아님)였고 재시작 후 재참여 확인 시 JOINLINK `{li}`를 보냈다(`winqt_openchat3.json` notes.join_kicked, notes.stale_room).
- [관찰] 공식 PC 클라이언트는 방을 만든 사람이 방장 권한을 넘긴 뒤에도 나가기를 누르자 DELETELINK `{li}`를 두 번 보냈다. 매번 `-805`(방장만 삭제 후 나가기 가능)를 받고 INFOLINK로 다시 조회했다. 구현은 현재 본인 등급 `mt/lmt=1`일 때만 삭제 요청을 만들고 전송한다. 일반 멤버 나가기 명령은 미관찰이다(`winqt_openchat3.json` notes.leave_bug).
- [관찰] 약 30분 동안 입장 관련 요청 약 5건 후 JOINLINK가 `-336`(참여 제한)을 반환했다. 이 표본으로 제한 기준을 정할 수 없다. 구현은 `errMsg,errUrl,errUrlLabel`을 보존하고 JOININFO·JOINLINK를 자동 재시도하지 않는다(`winqt_openchat3.json` notes.rate_limit).
- [관찰] PC 방장이 본 내보내기 목록은 GET `open.kakao.com/c/link/kickedMembers?linkId=` → `{kickedMembers[],status}`였다. 이전 표본에 없던 경로를 확인했다(`winqt_openchat.json` http.kicked_list, 실서버 24번).
- [관찰] 90일 이력 탭은 talk-pilsner GET `/openchat/v1/kick-histories?linkId=` → `{histories[],nextCursor,status}`였다. 항목은 `historyId, action`(`KICK`·`RELEASE`), `actionAt, actor, target`이다. 두 인물 모두 `userId,nickname,profileImageUrl,profileType`이 있고 `actor`에는 `linkMemberType`도 있었다.

### 24.6 보이스룸과 카드 표시

- [관찰] CHGMETA `meta.type=16`의 `content`에는 `liveon,title,startTime,updateTime,callId,blind` 등이, 17에는 `count`가 왔다. 종료 시 인원은 0, `liveon`은 false였다. MSG 52의 본문과 첨부에는 `vr_invite` 또는 `vr_bye`, 문자열 `callId`와 `duration`이 있다. 화면에만 표시한다(`winqt_openchat3.json` notes.voice_room).
- [관찰] 사다리 게임은 MSG 71의 `P.SID=talk_minigame`, `C.BUL[].BU.T="사다리 타기"`로 표시한다. OM 사진은 MSG 2에 `pushAlert=false`, `chatLog.msgId=0`이 왔다. 1:1 투표 마감 알림은 MSG 100의 `TID=votealert_txt_01`, `P.SID=talk_vote`, `P.ME`와 `C.Button.buttons[]`를 쓴다(`winqt_openchat3.json` notes.minigame, notes.photo_open, notes.poll_reminder).

### 24.7 개인별 방 설정과 오픈채팅 하트

- [관찰] PC에서 입장·퇴장 표시를 끄거나 켤 때 발신은 없었다. 꺼도 입퇴장 피드는 계속 왔다. 방 메뉴의 알림(종)·고정도 발신이 없었다. [추정] PC의 로컬 표시 설정이다.
- [관찰] 즐겨찾기(별)는 계정별 서버 설정이다. SETMCMETA `{chatId,type:"favorite",content:"true" 또는 "false"}` → `{revision,type,content,status}`로, `content`는 문자열이었다.
- [관찰] 오픈채팅 하트는 공개 집계되는 링크 좋아요다. REACT `{li,rt:1}`(추가) 또는 `{li,rt:0}`(취소)에 `{status,errMsg}`가 왔다.

## 25. 팀채팅

### 25.1 생성과 메시지

[관찰] PC의 새 채팅 → 팀채팅에서 ‘loco team’을 만들었다. LOCO CREATE는 없었고 HTTP 요청은 다음 순서였다. 키 관련 값은 생략하고 필드명만 적었다(바이너리는 base64).

1. alcatraz의 `exchangeKeys/status`에서 `keyPairHash, publicKey`를 확인했다.
2. 기기에서 처음 설정할 때는 My비밀번호 설정·확인으로 `zert/pin/v1` 아래 `salt`·`register`·`verify`를 거쳤다. `registerKey`에는 `hashedPrivateKey, pinEncryptedPrivateKey, pinHmac, serviceCode, tokenEncryptedPrivateKey, tokenHmac`이 있었다.
3. PUT `exchangeKeys`로 기기 공개키를 등록한 뒤 POST `exchangeKeys/members`를 보냈다.
4. POST `/alcatraz/v1/chat/create`의 본문은 `{backup,memberIds[],memberKeys[{encPrivateKey,encSymmetricKey,exchangePublicKey,userId}],name,permission{INVITE},privateKey,profileImageUrl,publicKey}`였다.

[관찰] 생성 직후 한 번 본 SYNCCREATE는 `{chatId,hostId,chatRoom}`이었다. `chatRoom`에는 `chatId,members,activeMemberIds[],watermarks[],lastMessage,lastUpdatedAt,lastLogId,newMessageCount,type,pushAlert,metaRevisions,metas[]`가 왔다. 방 유형은 `MultiChat`, 메타 항목은 `{type,revision,authorId,content,updatedAt}`이었다. 메타 3은 방 이름, 15의 내용은 `{warehouse:true,hostId,revision}`이었다. 이어 FEED 18(팀채팅 시작)을 받았다.

[관찰] 팀채팅의 LOGINLIST 행에는 방 이름이 없었다. GETMETAS 응답의 `mss`에는 방별 메타 배열이 있었고 유형 3의 `content`가 방 이름이었다.

[관찰] `mss` 원소의 키는 `c:i64`(방 ID)와 `ms`(메타 배열)이고, 메타의 키는 `type:i32, revision:i64, authorId:i64, content:str, updatedAt:i32`다(2026-12-22 Rust 세션). Rust는 GETMETAS·SYNCCREATE·CHGMETA에서 유형 3으로 이름을 갱신하고 유형 15가 있으면 `chats`에 `team: true`를 표시한다.

[관찰] CHATONROOM과 WRITE·MSG는 일반 그룹과 같았다. TLS 안의 LOCO 본문에서 `type=1,scope=1`의 평문과 같은 형식의 멘션 첨부를 확인했다. [추정] 방별 키는 ‘팀 데이터’ 저장소(warehouse)를 보호하는 용도로 보인다. [미확인] 유료 톡클라우드 백업은 켜지 않아 실제 키 사용처는 확인하지 못했다.

[추정] Rust는 SYNCCREATE로 추가되거나 생성된 방을 목록에 반영하고 기존 팀채팅에서 메시지만 읽고 쓴다. 키 교환과 팀채팅 생성은 구현하지 않았다.

### 25.2 관리와 부가 기능

[관찰] 팀채팅은 talk-pilsner POST `/alcatraz/v1/chat/update`로 관리했다. 오픈채팅에서 같은 FEED 11·12를 일으키는 요청은 LOCO SETMEMTYPE이다(24.4절).

| 요청 본문 | [관찰] 이후 LOCO 푸시 |
|---|---|
| `{chatId,addStaff:[userId]}` | FEED 11과 CHGMETA 유형 15(리비전 1 증가) |
| `{chatId,removeStaff:[userId]}` | FEED 12와 CHGMETA 유형 15 |
| `{chatId,permission:{INVITE}}`(`HOST`·`STAFF`·`MEMBER`) | CHGMETA 유형 15만 수신 |

[관찰] 변경 응답과 `chat/info`에 `chatId,name,hostId,accessiblePrevChat,accessibleLogId,status`(`ACTIVE`), `revision,memberRescueStatus,warehouseKeyUpdateStatus,warehouseBackupStatus,createdAt,permission{INVITE,WRITE,BOT},staff[],restrictions[]`가 있었다.

[관찰] 팀 데이터 탭은 GET `warehouse/{chatId}/usage`를 썼다. 브리핑 보드의 `jordy/talk/todo`와 `yessages`는 계정 단위였다. 팀 캘린더는 오픈채팅 일정의 moim과 달리 talk-pilsner `/calendar/talk/team/…`을 썼다.

## 26. 미확인 사항

- [관찰] `X-VC`의 생성 방식과 다른 빌드·설치·계정에서의 변화는 기록에 없다.
- [추정] GETCONF 또는 booking을 호출하는 조건, 경로 캐시가 없을 때의 동작은 미확인이다.
- [관찰] 자동 로그인 직후의 토큰 수명은 21절에서 확인했으나 `auto_login=true`의 전체 요청·응답은 이 벡터에 없다.
- [문서] `sources/mooo/internal/protocol/booking/booking.go`는 Mac의 전경 PING 주기를 `wifi.fgPingItv`에서 읽고 유효한 값이 없으면 180초를 쓴다.
- [추정] Windows의 PING 주기에 Mac 기본값을 적용할 근거는 부족하다. `rp`, `pcst`, `lbk`, `dtype`의 의미와 허용값, 상태에 따른 변화도 확인하지 못했다.
