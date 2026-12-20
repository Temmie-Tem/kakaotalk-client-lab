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

## 사용 범위와 제한

- 지금은 **본인 계정들만 참여하는 방**에서만 사용한다. 타인 사칭과 대량 발송은 금지한다. 허용 목록이 없거나 비면 시작하지 않는다. 답장에는 항상 봇 표시(기본 `[bot] `)가 붙는다.
- `status.user_id` 또는 지정한 `selfUserId`와 작성자가 같은 메시지는 무시한다. 구독 상태의 계정이 달라지면 중단한다. 수정·삭제·피드는 명령을 실행하지 않는다.
- 답장과 반응 시도는 방별 2초 간격, 전체 최근 60초간 10건이 기본이다. 초과분은 기록하고 즉시 버린다. 데몬 제한도 별도로 적용된다. 시간 초과나 연결 종료 시 전달 여부가 불확실하므로 명령을 자동 재전송하지 않는다.

## SDK와 IPC

```js
import { Bot } from './bot/bot.js';

const bot = new Bot({ allowChats: ['123456789'], prefix: '!', marker: '[bot] ' });
bot.command('ping', ctx => ctx.reply('pong'));
bot.on('state', ctx => console.log(ctx.event.state));
await bot.start();
```

- `command(name, handler)`와 `on(eventType, handler)`는 `ctx`를 받는다. `event`는 원본 이벤트, `chatId`, `logId`, `authorId`는 해당 값이 있으면 10진 문자열이다. `text`는 표시 본문, `args`는 명령어 뒤를 공백으로 나눈 배열이다. `reply(text)`와 `react(item)`은 같은 방과 로그를 대상으로 하며 성공 시 결과 객체, 제한·실패 시 `false`를 반환한다. `state`와 `error`는 방에 속하지 않는 알림이다.
- [DaemonClient](client.js)는 `{socketPath}` 또는 `{userId}`로 대상을 선택한다. 생략하면 CLI와 같은 방식으로 찾는다. `request(cmd, args)`와 `status`, `chats`, `history`, `send`, `reply`, `react`, `unreact`, `markRead`는 Promise를 반환한다. 기본 제한 시간은 15초(`timeoutMs`)이며 실패 시 `DaemonError.code`를 확인한다. 저수준 클라이언트를 직접 쓰면 봇의 허용 목록과 발신 제한은 적용되지 않는다.
- 응답과 이벤트의 안전한 정수는 `number`, 안전 범위 밖의 정수는 10진 문자열이다. ID 입력은 양의 i64 범위의 문자열, `bigint`, 안전한 정수를 받는다. 큰 ID는 처음부터 문자열이나 `123n` 같은 리터럴로 작성한다.
- `client.events().on('event', handler)`로 모든 구독 행을 받는다. `state`는 상태 행만, `reconnect`는 재접속 정보 `{delayMs, error}`를 알린다. 연결이 끊기면 구독만 1, 2, 4, 8, 16, 30초 간격으로 재시도한다. 종료할 때 `client.close()` 또는 `bot.stop()`을 호출한다.

Rust로 옮길 때도 [IPC 계약](../ARCH.ko.md#ipc-계약)을 그대로 쓴다. `UnixStream` 두 개에서 LF 단위로 JSON을 읽고 한쪽은 요청 ID로 응답을 연결한다. 다른 쪽은 `subscribe` 성공 후 `event`와 `action`으로 분기한다. 방·작성자 검사와 발신 제한을 유지하고 승인된 동작만 명령 연결로 보낸다.
