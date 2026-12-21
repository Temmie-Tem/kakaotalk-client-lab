# kakaolabd용 Node.js 봇

Linux에서 Node.js 20 이상으로 실행한다. 패키지 설치나 빌드는 필요 없다. 봇은 로컬 Unix 소켓만 사용하며 로그인과 세션 관리는 데몬이 담당한다.

## 실행

1. [데몬 실행 안내](../ARCH.ko.md#실행과-복구)에 따라 첫 번째 터미널에서 본인 계정으로 `kakaolabd`를 시작한다. 실제 데몬은 서버에 접속한다.
2. 저장소 루트의 다른 터미널에서 `loco/target/debug/kakaolabctl chats`로 방 ID를 확인한다. 소켓이 여러 개라면 먼저 `KAKAOLAB_USER_ID`를 지정한다.
3. 아래 숫자를 허용할 방 ID로 바꾼다. 여러 개면 쉼표로 구분한다.

```sh
KAKAOLAB_BOT_CHATS=123456789 node bot/examples/echo.js
```

다른 본인 계정으로 `!ping`, `!help`, `!echo 안녕`을 보낸다. 예제는 이벤트 종류와 상태 또는 ID만 출력한다. 에코는 줄바꿈을 공백으로 바꾸고 본문을 유니코드 코드 포인트 200개까지 돌려준다. Ctrl+C 또는 SIGTERM을 받으면 새 작업을 중단하고 이미 보낸 요청은 기존 제한 시간까지만 응답을 기다린다. 오프라인 테스트는 저장소 루트에서 `node --test bot/`으로 실행한다.

## 답장으로 첨부 확인 및 복사

[inspect.js](examples/inspect.js)도 `KAKAOLAB_BOT_CHATS`가 필수다. 위와 같이 데몬을 실행한 뒤 허용할 방을 지정한다.

```sh
KAKAOLAB_BOT_CHATS=123456789 node bot/examples/inspect.js
```

다른 본인 계정에서 확인할 메시지를 선택하고 **답장**으로 `!json` 또는 `!copy`를 보낸다. 봇은 답장(`kind=26`)의 `chat_log.src_log_id`로 같은 방의 원본을 찾는다. 두 명령을 일반 메시지로 보내거나 원본 ID가 없으면 사용법을 안내한다. 가려진 원본은 표시하거나 복사하지 않는다.

- `!json`은 첫 줄에 유형을, 다음 줄에 마스킹한 첨부 JSON을 표시한다. 카드에 `P.TP`, `P.SID`가 있으면 첫 줄에 함께 표시한다. 예를 들면 `[bot] type 71 (card) · Feed · SID=talk`이다. 원본의 `message`는 출력하지 않는다. 첨부 없는 텍스트는 `{"message_len":3}`처럼 본문의 유니코드 문자 수만 표시한다. 표시와 생략 문구 ` …(잘림)`을 포함해 답장 전체를 유니코드 스칼라 900개로 제한한다. 잘린 JSON은 파싱할 수 없을 수 있다.
- `!copy`는 텍스트(1)와 사진(2)만 데몬의 `forward`로 같은 방에 전달한다. 전달은 원본을 그대로 공유하며 별도 성공 답장은 보내지 않는다. 다른 유형이나 오류는 `[bot] `으로 시작하는 짧은 답장으로 안내한다.
- `!help`는 사용법을 표시한다.

[마스킹 함수](mask.js)는 원본을 바꾸지 않고 다음 규칙을 중첩된 객체와 배열에도 적용한다.

- `k`, `hfac`, `hfacl`, `kl`, `tk`, `token`, `accessToken`, `access_token`, `cdrToken`, `rsc`의 값은 `<len N>`으로 표시한다. 문자열은 문자 수, 배열은 항목 수를 쓴다. 대소문자를 구분하므로 카드의 `K`는 내부 필드별로 처리한다. `P.A.code`는 `<44자>`처럼 길이만 남긴다.
- URL은 스킴, 호스트, 경로를 남기고 사용자 정보를 제거한다. 쿼리나 프래그먼트가 있으면 `?…`로 대체한다. 9자리 이상 정수, 숫자 문자열, 숫자로 된 객체 키는 `<id>`로 표시한다.
- 첨부 안의 일반 문구와 URL 경로는 남는다. **마스킹하지 않은 전체 결과는 로컬에서만** `loco/target/debug/kakaolabctl inspect <chat_id> <log_id>`로 확인한다. 로컬 IPC의 `client.inspect(chatId, logId)`도 같은 데이터를 받으므로 그 결과를 그대로 채팅이나 로그에 출력하지 않는다. 데몬이 오프라인이면 캐시 조회만 가능하며, 캐시에 원본이 없으면 `not_found`다.

## owner 전용 `!send <json>`

`inspect.js` 실행 시 `KAKAOLAB_BOT_OWNERS`에 작성자 ID를 쉼표로 구분해 지정한다. 미설정 시 `!send`와 `!fmt`가 비활성화된다. 허용한 방에서 아래 `<id>`를 따옴표 없는 숫자 ID로 바꿔 보낸다. `len`은 `@`를 뺀 닉네임 글자 수다.

```text
!send {"type":1,"msg":"@이름 안녕","extra":{"mentions":[{"at":[1],"len":2,"user_id":<id>}]}}
```

`type`은 양의 정수, `extra`는 객체 또는 객체를 담은 JSON 문자열이다. `!json`에 나온 첨부는 통째로 `extra`에 넣고, `<id>`나 `<len N>`처럼 가려진 값은 실제 값으로 바꾼다. 그대로 두거나 `type`·`msg`·`extra` 밖에 다른 항목을 쓰면 보내지 않고 안내한다. 봇은 본문 **끝**에 ` [bot]`을 붙여 같은 방에 보내고(앞에 붙이면 `richText`·`spoilers`의 위치값이 밀린다) 성공 답장은 생략한다. 이모티콘처럼 `msg`가 비어 있으면 ` [bot]` 표시도 붙지 않는다. [데몬](../ARCH.ko.md#명령)은 서명된 카드의 재전송을 막기 위해 첨부의 중첩 객체와 배열에서도 `A`, `K`, `ka` 키를 거부한다.

## owner 전용 `!fmt <text>`

`!fmt 오늘은 **맑음**, 내일은 ||비||`처럼 보내면 봇이 같은 방에 서식을 적용한 텍스트를 보낸다.

| 표기 | 서식 |
| --- | --- |
| `**글자**` | 굵게 |
| `__글자__` | 기울임 |
| `~~글자~~` | 취소선 |
| `\|\|글자\|\|` | 스포일러 |

기호를 두 개씩 써야 서식이 적용된다. `안녕~`이나 `user_name`은 그대로 보낸다. `*`, `_`, `~`, `|`, `\` 앞에 `\`를 붙이면 해당 문자 하나를 그대로 쓴다. 서식의 시작 위치와 길이는 기호를 제거한 본문의 UTF-16 코드 단위(JS 문자열의 `.length`)로 센다.

## 사용 범위와 제한

- 지금은 **본인 계정들만 참여하는 방**에서만 사용한다. 타인 사칭과 대량 발송은 금지한다. 허용 목록이 없거나 비면 시작하지 않는다. 답장에는 항상 봇 표시(기본 `[bot] `)가 붙는다.
- `status.user_id` 또는 지정한 `selfUserId`와 작성자가 같은 메시지는 무시한다. 구독 상태의 계정이 달라지면 중단한다. 수정·삭제·피드는 명령을 실행하지 않는다.
- 답장·반응·전달·`!send`·`!fmt` 시도는 방별 2초 간격, 전체 최근 60초간 10건이 기본이다. 초과분은 기록하고 즉시 버린다. 데몬 제한도 별도로 적용된다. 시간 초과나 연결 종료 시 전달 여부가 불확실하므로 명령을 자동 재전송하지 않는다.

## SDK와 IPC

```js
import { Bot } from './bot/bot.js';

const bot = new Bot({ allowChats: ['123456789'], prefix: '!', marker: '[bot] ' });
bot.command('ping', ctx => ctx.reply('pong'));
bot.on('state', ctx => console.log(ctx.event.state));
await bot.start();
```

- `command(name, handler)`와 `on(eventType, handler)`는 `ctx`를 받는다. `event`는 원본 이벤트, `chatId`, `logId`, `authorId`는 해당 값이 있으면 10진 문자열이다. `text`는 표시 본문, `args`는 명령어 뒤를 공백으로 나눈 배열이다. `reply(text)`와 `react(item)`은 같은 방과 로그를 대상으로 하며 성공 시 결과 객체, 제한·실패 시 `false`를 반환한다. `forward(sourceLogId)`는 같은 방으로만 전달하며 제한 시 `false`를 반환하고 데몬 오류는 호출자에게 전달한다. `state`와 `error`는 방에 속하지 않는 알림이다.
- [DaemonClient](client.js)는 `{socketPath}` 또는 `{userId}`로 대상을 선택한다. 생략하면 CLI와 같은 방식으로 찾는다. `request(cmd, args)`와 `status`, `chats`, `history`, `inspect`, `send`, `sendRaw`, `reply`, `react`, `unreact`, `markRead`는 Promise를 반환한다. 기본 제한 시간은 15초(`timeoutMs`)이며 실패 시 `DaemonError.code`를 확인한다. 저수준 클라이언트를 직접 쓰면 봇의 허용 목록과 발신 제한은 적용되지 않는다.
- 응답과 이벤트의 안전한 정수는 `number`, 안전 범위 밖의 정수는 10진 문자열이다. ID 입력은 양의 i64 범위의 문자열, `bigint`, 안전한 정수를 받는다. 큰 ID는 처음부터 문자열이나 `123n` 같은 리터럴로 작성한다.
- `client.events().on('event', handler)`로 모든 구독 행을 받는다. `state`는 상태 행만, `reconnect`는 재접속 정보 `{delayMs, error}`를 알린다. 연결이 끊기면 구독만 1, 2, 4, 8, 16, 30초 간격으로 재시도한다. 종료할 때 `client.close()` 또는 `bot.stop()`을 호출한다.

Rust로 옮길 때도 [IPC 계약](../ARCH.ko.md#ipc-계약)을 그대로 쓴다. `UnixStream` 두 개에서 LF 단위로 JSON을 읽고 한쪽은 요청 ID로 응답을 연결한다. 다른 쪽은 `subscribe` 성공 후 `event`와 `action`으로 분기한다. 방·작성자 검사와 발신 제한을 유지하고 승인된 동작만 명령 연결로 보낸다.
