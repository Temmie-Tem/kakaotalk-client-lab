## 실계정에서 카드 스키마 수집

친구와의 대화가 있는 실계정으로 VM에 로그인할 때는 `kakao_log.py` 대신
`card_schema.py`만 실행합니다. 저장소 루트에서 아래 명령을 사용하세요.
WireGuard 설정 파일 경로는 기존 VM과 같은 경로로 지정합니다.
원본 로거 `kakao_log.py`는 `password`와 My비밀번호 필드를 가리지만 토큰과 메시지 본문은 그대로 기록합니다. `mitmdump`가 중지된 동안에는 VM에서 네트워크를 사용할 수 없습니다.

```sh
.toolchain/mitm/bin/mitmdump -q --set confdir=pc/mitm/conf \
  --mode wireguard:pc/mitm/conf/wireguard.conf@51820 -s pc/mitm/card_schema.py
```

본문은 메모리에서만 해석하고 스키마와 통계만 `pc/mitm/captures/schema-YYYYmmdd-HHMMSS.json`
(권한 `0600`)에 저장합니다. 기본 트래픽 출력을 끄는 `-q`를 유지하고 원본 저장 옵션
(`-w` 등)은 사용하지 마세요. 실행 중에는 최대 10초에 한 번, 정상 종료 시 한 번 더 저장합니다.

`card_templates`의 키는 `[메시지 유형, P.TP, P.SID, TID]` 순서입니다.
개인정보가 섞일 수 있는 미등록 필드와 경로는 `{key}`, `{id}`로 묶이며,
허용된 열거값도 경로별 50종을 넘으면 `{other}`로 묶입니다.

기존 JSONL을 오프라인에서 확인할 때는 다음과 같이 별도 파일로 출력합니다.

```sh
.toolchain/mitm/bin/python pc/mitm/card_schema.py --replay input.jsonl --out schema.json
```

## 장시간 캡처

[관찰] 캡처 프록시는 TCP 연결이 600초 동안 유휴 상태면 `Closing connection due to inactivity`를 기록하고 연결을 닫았습니다. 공식 PC 앱의 LOCO PING도 600초 간격이어서 PING 직전에 프록시가 먼저 끊을 수 있습니다. 장시간 관찰할 때는 mitmproxy의 `tcp_timeout`을 600초보다 길게 설정하세요.
