# 카카오톡 독립 클라이언트의 Rust 구현 가능성

2026-12-19 KST · 공개 Go 소스 두 건과 로컬 실행 결과

**mooo를 주된 설계 참고 자료로 권한다.** 일반 메시지와 대화방별 진행 상태를 처리하는 코드가 Matrix UI와 분리돼 있다. 특히 수신 처리에 실패한 상황과 발신 결과를 모르는 상황을 다르게 다룬다. kakaobridge는 표시 형식과 기능별 지원 방향을 비교하기 좋다. 둘 다 실제 브리지 실행에는 다른 소프트웨어가 필요하며, 자체 Rust 클라이언트의 카카오톡 서비스 호환 여부는 미검증이다.

## 조사 기준과 규모

| 고정한 원본 | 테스트 외 Go 파일 / 줄 | 테스트 파일 / 줄 | 최상위 테스트 통과 / 건너뜀 / 실패 |
|---|---:|---:|---:|
| [mooo · cffe9655](https://github.com/frrad/mooo/tree/cffe9655b0abe364c78fab74fff68a7d1a963292) · [MIT](sources/mooo/LICENSE) | 189 / 34,749 | 258 / 48,653 | 1,319 / 1 / 0 |
| [kakaobridge · b499c3ab](https://github.com/libhwang50/kakaobridge/tree/b499c3ab7cc0db0aadd01c1aad0eeb6988035bf7) · [AGPL-3.0](sources/kakaobridge/LICENSE) | 34 / 9,595 | 33 / 4,094 | 126 / 13 / 0 |

두 저장소의 main을 얕게 복제했다. 줄 수는 Git에 등록된 Go 파일 전체로, 도구·주석·빈 줄도 포함한다. 구현량 추정의 참고치다. 주요 송수신 경로와 관련 테스트를 선별해 읽었다. 전체 코드의 모든 분기를 검토한 것은 아니다.

Go 1.27.5로 외부 네트워크가 차단된 Bubblewrap 안에서 goolm 태그로 전체 패키지 테스트를 실행했다. mooo의 하위 테스트 821건은 중복 합산하지 않았다. mooo는 서브프로세스 전용 함수 하나가 최상위 실행에서 제외됐다. kakaobridge는 공개본에 없는 캡처·미디어에 의존하는 13건이 빠졌다. 여기에는 채팅 기록과 발신 응답 해석 시험도 있다. 테스트 수를 실서비스 성공률로 환산할 수 없다. [집계](evidence/summary.txt) · [mooo 원본 로그](evidence/mooo.jsonl) · [kakaobridge 원본 로그](evidence/kakaobridge.jsonl)

## 실제 연결된 기능

다음은 코드상 실행 경로다. 수신은 카카오톡에서 브리지 쪽으로, 발신은 그 반대 방향으로 정의했다. 링크는 이번에 내려받은 고정 커밋의 소스다.

| 기능 | mooo | kakaobridge |
|---|---|---|
| 계정 연결 | [QR 로그인 흐름](sources/mooo/internal/bridge/connector/login.go#L176) | [보조 기기 등록 흐름](sources/kakaobridge/kknet/login.go#L54) |
| 일반 텍스트 | [수신 변환](sources/mooo/internal/bridge/connector/convert.go#L69), [발신](sources/mooo/internal/bridge/connector/client.go#L833), [독립 클라이언트 메서드](sources/mooo/internal/client/client.go#L668) | [수신 이벤트](sources/kakaobridge/kknet/pump.go#L844), [발신·응답 ID 반영](sources/kakaobridge/kknet/client.go#L551), [서식](sources/kakaobridge/kknet/format_in.go) |
| 인용 답장 | [수신](sources/mooo/internal/bridge/connector/convert.go#L432)과 [발신](sources/mooo/internal/bridge/connector/client.go#L840). 원문 정보가 필요하며 일부 미디어 답장은 제한 | [인용 관계 수신](sources/kakaobridge/kknet/media.go#L63). 발신 시 원문 연결을 전송하는 경로는 확인하지 못함 |
| 사진·영상·파일 | [수신 변환](sources/mooo/internal/bridge/connector/convert.go#L76), [사진·앨범·파일·동영상 발신](sources/mooo/internal/bridge/connector/outbound_media.go#L110). 오디오 입력을 파일로 보낼 수 있어도 음성메시지 생성과는 다름 | [수신](sources/kakaobridge/kknet/media.go#L56)과 [발신](sources/kakaobridge/kknet/client.go#L560). 스티커 발신은 사진 처리, 오디오 발신은 명시적으로 거부 |
| 읽음·반응 | [읽음 수신과 발신](sources/mooo/internal/bridge/connector/read_receipts.go#L52), [반응 추가·취소](sources/mooo/internal/bridge/connector/reactions.go#L153), [반응 재동기화](sources/mooo/internal/bridge/connector/reaction_resync.go) | [읽음 수신](sources/kakaobridge/kknet/pump.go#L1291), [반응 조회·반영](sources/kakaobridge/kknet/reactions.go#L293). 반대 방향은 미지원 |
| 수정·삭제 | [수신](sources/mooo/internal/bridge/connector/convert.go#L90)과 [조건부 발신](sources/mooo/internal/bridge/connector/outbound_edits.go#L38). 코드가 작성자·유형·경과 시간을 검사 | [기존 메시지 수정 수신](sources/kakaobridge/kknet/pump.go#L1115), [기록 재조회 시 삭제 반영](sources/kakaobridge/kknet/pump.go#L1031). 발신 미지원 |
| 방 관리 | [일반 그룹 생성](sources/mooo/internal/bridge/connector/group_create.go#L54)은 기존 Matrix 방과 다른 참여자 2명 이상 필요. 이 경로의 새 1대1 방 생성은 거부 | [기존 방과 참여자 정보 반영](sources/kakaobridge/kknet/pump.go#L374). 팀·오픈채팅 메타데이터 처리. 새 방 생성 미지원 |
| 접속 복구·과거 기록 | [재연결 및 중단 조건](sources/mooo/internal/bridge/connector/lifecycle.go#L223), [기록 페이지 처리](sources/mooo/internal/bridge/connector/history_pages.go#L41). 시작 시 기록 취득은 [기본 꺼짐](sources/mooo/internal/bridge/connector/example-config.yaml#L10), 과거 타임라인 삽입은 서버 기능에 의존 | [재연결](sources/kakaobridge/kknet/pump.go#L720), [방별 기록 조회](sources/kakaobridge/kknet/pump.go#L617)는 한 번에 최대 20페이지. 전체 대화 복원 보장 없음 |

mooo README의 ‘진행 중’ 항목 중 이미 코드와 로컬 테스트가 있는 것이 많다. 예를 들어 [통화 변환](sources/mooo/internal/bridge/connector/call.go#L31)은 통화 기록을 알림으로 표현한다. 음성·영상 통화를 직접 수행하는 기능까지 확인한 것은 아니다.

## Rust로 옮길 핵심

1. **수신 완료와 읽음을 분리한다.** mooo는 [진행 위치와 미복구 구간, 읽음 위치](sources/mooo/internal/continuity/continuity.go#L77)를 따로 저장한다. [수신 처리 확인](sources/mooo/internal/bridge/connector/client.go#L551) 후에만 해당 메시지의 처리 위치를 전진시킨다. 최댓값만 저장하면 늦게 도착한 과거 메시지가 빠질 수 있다.
2. **재연결과 재발송을 분리한다.** mooo는 [발신 시도](sources/mooo/internal/bridge/connector/outbound_attempts.go#L14)를 Matrix 이벤트별로 선기록하고 30일 보존 기준을 둔다. [모의 통합 시험](sources/mooo/internal/bridge/connector/scripted_backend_integration_test.go#L73)은 실패한 수신 2번을 실시간 3번보다 먼저 확정하고, 발신 결과가 불명확할 때 전송을 한 번만 수행한다. 이는 상대에게 정확히 한 번 도착했다는 보장과 다르다.
3. **Matrix에 있던 책임을 명시한다.** mooo의 client·protocol·continuity는 각각 6,796·10,447·539줄이고 bridge 쪽만 13,848줄이다. kakaobridge도 kknet이 4,906줄이다. Matrix를 빼면 기본 메시지 모델 외에 이벤트 키 발급, 사용자·방 매핑, 중복 방지, 기록 보관과 재연결 조정이 필요하다. 먼저 Rust 라이브러리와 CLI 한 프로세스로 시작하고 저장소 경계는 계정과 방을 함께 키로 잡는다. 별도 데몬과 GUI 분리는 이후에 결정한다.
4. **참조 범위를 구분한다.** mooo의 MIT 표기와 kakaobridge의 AGPL 표기는 서로 다르다. 이번 Rust 예제는 동작을 비교하는 자체 코드다. 두 구현의 등록 방식이나 저장 형식이 서로 호환된다는 전제를 두지 않았다.

## 직접 실행한 Rust 비교

[Go 시험 A](proof/mooo_test.go)와 [시험 B](proof/kakaobridge_test.go)를 임시 복사본에만 넣고 실제 Go 함수를 호출해 [합성 입력과 기대 결과](evidence/cases.txt)를 만들었다. [Rust 1.93.1 예제](proof/state.rs)는 외부 크레이트 없이 같은 연산을 수행한다.

| 비교 범위 | x86_64 Linux | QEMU AArch64 Linux |
|---|---:|---:|
| mooo 두 방의 진행 위치, 역순·중복, 읽음, 누락 구간 병합·해소, 파일 재로딩, 2⁵³ 초과 ID | 18/18 | 18/18 |
| kakaobridge 읽음 위치를 실제 표시 메시지에 대응 | 15/15 | 15/15 |
| kakaobridge 한글·이모지·HTML 특수문자 등의 단일 굵은 글자 범위 | 7/7 | 7/7 |

[실행 로그](evidence/rust.txt). 동일 사례를 두 환경에서 반복했다. Rust 파일은 독자적인 시험용 형식으로 같은 프로세스에서 다시 읽었다. Go 저장 파일과의 호환성, 프로세스 강제 종료 시 복구, 모든 서식 조합, 실제 ARM64 전력·메모리 성능은 시험하지 않았다.

**별도 경계 시험에서 발견한 차이** — [kakaobridge 읽음 인덱스](sources/kakaobridge/kknet/pump.go#L1190)에 1~20,001을 차례로 넣으면 20,000개를 유지하려던 코드가 초과분인 1개 길이의 배열을 만든다. [Go 실행 결과](evidence/kakaobridge.vectors)에서는 ID 2 하나만 남아 20,001의 읽음 대상도 2였다. Rust 예제는 최근 20,000개를 유지해 20,001을 반환했다. 이 차이는 일치한 40건과 별개다. 영향은 메모리의 읽음 표시 대상 선택에서 관찰했으며 메시지 본문이나 DB가 삭제됐다는 의미는 없다. 원본은 수정하지 않았다.

## 재현

Ubuntu 26.04 x86_64에서 GCC, AArch64 GNU 크로스 링커·런타임, QEMU user, Bubblewrap, Python 3을 사용했다. 두 Git 사본을 유지한 상태에서 다음 명령을 사용한다. 첫 단계만 도구와 모듈을 내려받아 임시 디렉터리에 풀고, 뒤 단계는 로컬에서 실행한다. 준비 단계는 약 1.7 GiB의 임시 공간을 사용한다. 기존 결과를 보존하려면 작업 폴더 복사본에서 실행한다.

```sh
bash prepare-review.sh
bash run-isolated-tests.sh
python3 summarize.py
bash run-rust.sh
```

두 Rust 타깃과 링커가 이미 준비돼 있으면 저장된 비교 사례로 마지막 명령만 실행할 수 있다. 서버 접속, 실계정 로그인, 메시지 발송, Android 기기 조작은 하지 않았다. 다음 실험은 로컬 두 계정의 합성 대화에서 수신 저장 직전·직후 프로세스를 종료하고 재개해 누락과 중복을 확인하는 것이다.
