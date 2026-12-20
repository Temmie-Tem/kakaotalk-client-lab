# 카카오톡 PC판의 호출 경로를 확인하는 방법

2026년 12월 19일 · Windows 26.11.0.552 · Linux x86-64, Proton Experimental / Wine 11.0

**우선 확인할 질문은 송수신 요청이 일어난 시점의 스택에 앱 코드가 남는가이다.** 현재 환경에서 WineDbg의 기초 동작을 검증했다. Windows에서는 Winsock 이벤트와 스택을 함께 측정하는 방식을 우선 검토한다. 양쪽 모두 아직 공식 앱의 채팅 호출 경로를 확인하지 못했다.

> **후속 실험** · [실제 카카오톡에 WineDbg를 연결한 결과](runtime/dbg-check/REPORT.ko.md)에서 시작 시 연결 유지와 초기화 후 연결을 각각 시험했다. 초기화 후 두 차례 모두 예외가 나타나 송수신은 측정하지 못했다.

## 기존 결과로 복원할 수 있는 범위

[기존 perf 보고서](runtime/20261219-025326/performance/20261219-032250/REPORT.ko.md)와 해당 폴더의 검증 항목 5개를 재확인했다. 총 372,096개 표본에서 KakaoTalkUI 모듈명이 남은 표본은 10개였다. 확인된 소켓 문맥은 X11과 DNS였다. 저장 당시 시각, 스레드, 분류와 일부 이름만 남겼다. 원본 주소가 빠져서 새 해석 도구를 도입해도 기존 미해석 프레임의 이름을 역산할 수 없다. 패킷을 기록한 시험과 perf 시험은 별개다.

설치본과 본체 SHA-256은 [기존 기록](evidence/sha256.txt)과 일치했다. 추출한 배포본에서 PDB 파일은 발견되지 않았다. x64 PE 헤더의 예외 디렉터리 크기는 KakaoTalkUI.exe 2,157,240 B, Qt6Network.dll 183,816 B, Qt6Core.dll 157,836 B였다. [x64 스택 복원 정보](https://learn.microsoft.com/en-us/cpp/build/exception-handling-x64)가 들어갈 영역이 존재한다. 실제로 모든 호출자를 복구할 수 있다는 보장은 없다.

**스택 복원과 이름 확인은 별개다.** 모듈 내 상대 위치가 반복되는지를 비교할 수 있어도, 비공개 C++ 함수 이름과 소스 행을 해석하려면 일반적으로 해당 빌드와 일치하는 [심벌](https://learn.microsoft.com/en-us/windows-hardware/test/wpt/symbol-support)이 필요하다. PDB가 배포물에 없다는 사실만 확인했으며 별도 제공 여부는 미확인이다.

## 방법별 판단

| 목적 | 후보 | 검증 수준과 한계 |
|---|---|---|
| 현재 Wine에서 스레드별 호출자 확인 | [WineDbg](https://manpages.debian.org/trixie/wine/winedbg.1.en.html) | 임시 환경의 cmd.exe 시작 시 ntdll 3개 프레임을 확인했다. 짧은 송수신을 자동 포착하는지, 앱 프레임이 남는지는 미검증이다. 디버거가 실행 타이밍에 영향을 줄 수 있다. |
| Windows에서 메시지 시점의 I/O 요청과 완료 비교 | [Winsock ETW](https://learn.microsoft.com/en-us/windows/win32/winsock/winsock-tracing-levels)와 [WPR 이벤트 스택](https://learn.microsoft.com/en-us/windows-hardware/test/wpt/eventprovider), WPA | 문서로 확인한 우선 후보. 정상 송수신의 요청과 완료는 상세 수준에 포함된다. 해당 이벤트에 실제 사용자 영역 스택이 실리는지 먼저 검증한다. 커널이나 작업 스레드만 보일 수 있다. |
| Windows에서 특정 순간의 호출자 점검 | [WinDbg](https://learn.microsoft.com/en-us/windows-hardware/drivers/debugger/calls-window) | 스레드의 현재 스택을 검토한다. 관찰한 시점보다 앞선 다른 스레드의 원인은 별도 증거가 필요하다. |
| 파일 처리 시점과 교차 확인 | [Process Monitor](https://learn.microsoft.com/en-us/sysinternals/downloads/procmon) | WAL 파일 작업과 스레드 스택 확인용 보조 수단이다. 파일을 쓴 코드가 네트워크를 담당한다고 결론 내릴 수 없다. |

## 이번에 로컬에서 시험한 범위

[격리 시험](check_winedbg_offline.sh)은 전용 임시 Wine 환경에서 Wine 기본 cmd.exe만 실행한다. 호스트의 사용자 프로필과 카카오톡 배포본을 연결하지 않았고 네트워크 인터페이스는 루프백만 보였다. [실행 로그](evidence/winedbg-startup.txt)에 임시 X11 디렉터리 소유권과 machine-id 관련 경고가 있지만, 스택 출력과 시험 프로세스 종료를 확인했다. 이 결과는 도구가 실행된다는 근거다. 로그인 프로필을 다시 열거나 새로운 메시지를 보내지 않았다.

## 실험 성공 기준

1. **도구 검증**. 소유한 테스트 프로그램에서 알려진 호출 순서의 로컬 송수신을 실행한다. 요청과 완료를 분리해 스레드와 호출자를 확인한다. 앱 프레임까지 복원되지 않으면 해당 환경에서의 결과는 시스템 이벤트로 한정한다.
2. **실제 앱의 반복 관찰**. 유휴, 입력만, 발신만, 수신만, 창 표시와 최소화를 구분한다. 동일 빌드에서 시각과 스레드, 스택별 반복 횟수를 대조한다. 네트워크 이벤트가 있더라도 DNS, 화면 갱신, 동기화와 구분되지 않으면 채팅 경로로 판정하지 않는다.
3. **비동기 처리 구분**. [Windows 비동기 I/O](https://learn.microsoft.com/en-us/windows/win32/winsock/overlapped-i-o-and-event-objects-2)는 데이터 도착 전에 수신을 요청할 수 있고 완료 순서도 달라질 수 있다. 수신 요청의 스택 하나로 수신 후 화면 처리까지 설명할 수 없다. 작업 큐를 건너면 각각의 스택을 별도 증거로 남긴다.
4. **기록 범위**. 비교표에는 상대 시각, 익명화한 스레드 구분, 요청·완료, 모듈과 프레임 식별값만 남긴다. Winsock 상세 이벤트에는 버퍼 주소와 길이 등이 포함될 수 있어 [이벤트 필드](https://learn.microsoft.com/en-us/windows/win32/winsock/winsock-tracing-event-details)를 먼저 검토한다. 인증 정보, 메시지 본문, 전체 메모리 덤프는 이 비교에 필요하지 않다.

최종 판정은 시스템 이벤트 관찰, 앱 모듈까지 스택 확인, 심벌로 함수명 확인, 스레드 사이의 인과관계 확인으로 나눠 기록한다. 시간상 함께 나타난 것만으로 함수 간 연결을 확정하지 않는다.
