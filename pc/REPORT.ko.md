# 카카오톡 Windows 26.11.0.552 분석

2026-12-19 02시 37분 KST에 [카카오의 Windows 다운로드 페이지](https://www.kakaocorp.com/page/service/all)가 가리킨 [공식 설치 파일](https://lk.kakaocdn.net/talkpc/talk/qwin64/KakaoTalk_Setup.exe)을 받았다. 이 URL의 내용은 갱신될 수 있다. 이번에 확인한 최신 버전의 범위는 이 배포 경로다. Microsoft Store 및 설치 후 업데이트 채널은 확인하지 않았다.

## 로그인 전에도 설정용 SQLite를 사용한다

계정이 없는 새 환경에서 약 6초 뒤 두 파일과 각각의 WAL·SHM 보조 파일을 관찰했다. 별도로 생성한 두 환경에서 일반 SQLite 헤더가 있는 파일에만 읽기 전용으로 테이블 이름과 저널 모드를 질의했다. 데이터 행은 읽지 않았다.

| 파일 | 관찰 | 해석 |
|---|---|---|
| `talkSetting.db` | SQLite 3 헤더, `TalkSetting` 테이블, `wal` 저널 모드 | 설정용 SQLite가 로그인 없이 생성됨 |
| `users/actionLog.edb` | 일반 SQLite 헤더 없음. 6초에서 15초 사이 WAL이 20,632바이트에서 41,232바이트로 증가 | 앱 시작 중 파일이 변했다. 파일명만으로 내용이나 암호화 방식을 확정할 수 없음 |

30초 시점에 두 파일과 보조 파일 4개를 합친 논리적 크기는 127,352바이트였다. 이 수치로 메시지당 디스크 쓰기량을 계산할 수는 없다. [관찰 기록](evidence/offline2.txt) · [비교 실행](evidence/qt-software.txt) · [파일 크기 집계](evidence/summary.txt)

[빌드 의존성 파일](extracted/bin/licenses/qt-corresponding-source/vcpkg.json#L85)은 SQLCipher 최소 버전 4.6.1#2와 SQLiteCpp의 sqlcipher 기능을 명시한다. 카카오가 패키지에 안내한 [오픈소스 고지](https://t1.kakaocdn.net/osa/notice/1099/1xYcjt8aHv/NOTICE.html)에도 두 라이브러리가 나온다. [SQLCipher](https://www.zetetic.net/sqlcipher/)는 SQLite 데이터베이스 암호화를 지원한다. 특정 파일에서 이 기능이 활성화됐는지는 별도로 확인해야 한다.

**메시지 저장에 관한 결론은 보류한다.** 로그인하지 않았으므로 대화방을 열었을 때 생성되는 파일, 메시지 저장 형식, 동기화 위치와 메시지 본문의 저장 관계, 재시작 후 읽을 수 있는 기록의 범위는 확인하지 않았다.

## 배포본과 실행 구조

- 압축된 [설치 파일](KakaoTalk_Setup.exe)은 87.40 MiB의 x86 NSIS 프로그램이다. 실제 [KakaoTalkUI.exe](extracted/bin/KakaoTalkUI.exe)는 59.19 MiB의 Windows x86-64 프로그램이다. 둘 다 버전 26.11.0.552다.
- 두 파일의 Authenticode 서명 주체는 Kakao Corp.다. osslsigncode 2.13과 시스템 CA로 [설치 파일](evidence/signature.txt)과 [실행 파일](evidence/app-signature.txt)의 서명 및 타임스탬프를 검증했다. [SHA-256](evidence/sha256.txt) · [HTTP 헤더](evidence/headers.txt)
- 7-Zip으로 추출한 339개 파일은 168.19 MiB다. 설치 보조 파일이 포함된 합계다. 내장 version.info의 일반 항목 189개와 선택 항목 110개 모두 추출한 파일의 SHA-256과 일치했다. 그 목록 자체의 서명을 별도로 검증하지는 않았다. [패키지 집계](evidence/metadata.json)
- [카카오 제공 빌드 정보](extracted/bin/licenses/qt-corresponding-source/build-info.txt#L14)는 Qt 6.10.3과 MSVC C++ 19.50.35725.0을 명시한다. PE 가져오기 목록에서도 Qt Quick, QML, Widgets, Network, Multimedia 등 Qt DLL 12개를 확인했다. Windows용 WebView2 의존성도 선언된다. 웹 기능이 어느 화면에서 실행되는지는 확인하지 않았다.

| 추출 파일 분류 | MiB | 비중 |
|---|---:|---:|
| Qt DLL, 플러그인, QML, 번역 | 85.17 | 50.6% |
| KakaoTalkUI.exe | 59.19 | 35.2% |
| 그래픽 컴파일러 관련 DLL 3개 | 19.61 | 11.7% |
| 기타 | 4.22 | 2.5% |

크기는 파일 경로별 합계다. 해당 비율을 실행 중 메모리 점유율로 해석할 수 없다.

## 오프라인 실행 관찰

Linux x86-64에서 Steam Proton Experimental의 Wine 11.0, Xvfb 1280×900과 소프트웨어 렌더링을 사용했다. 매번 Bubblewrap 안에 새 Wine 환경을 만들고 설치 파일에서 추출한 앱을 실행했다. 기존 사용자 홈, 실제 디스플레이, 외부 네트워크, 물리 기기를 연결하지 않았다. 루프백 통신은 가능했다. 30초 후 격리한 Wine을 종료하고 임시 프로필을 폐기했다.

처음에는 Wine의 그래픽 라이브러리가 누락돼 [실행 실패](evidence/attempt1.stderr)했다. 동봉된 Wine 그래픽 라이브러리를 임시 프로필에 추가한 [첫 실행](evidence/offline.txt)에서는 ICU 관련 경고가 발생해 아래 비교에서 제외했다. 이후 같은 Wine 배포본의 ICU 구성 요소를 추가했다. 가상 환경의 오디오·블루투스 등 일부 [경고](evidence/offline2.stderr)는 남았다.

| 실행 조건 | 30초 RSS | 30초 PSS | 10~30초 CPU | 스레드 |
|---|---:|---:|---:|---:|
| [기본 Qt 설정](evidence/offline2.txt) | 633.8 MiB | 549.0 MiB | 약 0.30% | 113 |
| [QT_QUICK_BACKEND=software 지정](evidence/qt-software.txt) | 634.0 MiB | 549.2 MiB | 약 0.30% | 113 |

CPU는 단일 코어 기준이며 메인 프로세스의 Linux CPU 시간 차이로 구했다. 공유 메모리를 모두 세는 RSS와 비례 배분하는 PSS 모두 Wine과 렌더링 환경의 영향을 받는다. 별도 Wine 프로세스는 제외했다. 각 조건 1회로, 실제 렌더러 전환 여부까지 확인하지 않았다. Windows 네이티브 유휴 사용량, 로그인 성공, 장기 안정성이나 Rust 대비 절감률을 의미하지 않는다.

## Rust 설계에 적용할 점

1. 로그인 전 설정, 방별 처리·읽음 위치, 대화 본문 보관을 분리한다. 설정용 DB의 존재만으로 자체 클라이언트에 메시지 DB가 필수라는 결론은 나오지 않는다.
2. 메시지 본문을 남기지 않는 CLI라도 재접속 후 중복 방지가 필요하면 최소한의 진행 위치를 보관한다. 수신 완료와 읽음 확인은 각자 전진시킨다.
3. 대화 검색이나 오프라인 열람을 구현할 때 SQLite를 비교한다. 저장소 비용은 동일한 합성 대화에서 저장 유무만 바꿔 측정하고, UI 비용은 같은 코어의 CLI와 GUI를 별도로 측정한다.

## 로컬 재검증

현재 PC 디렉터리에 원본, 추출 파일과 검증 도구를 보관했다. Ubuntu 패키지로 받은 도구는 이 디렉터리 아래에만 풀었다. 아래 명령은 원래 실행 기록을 덮어쓰지 않는다.

```bash
cd kakaotalk-client-lab/pc
sha256sum -c evidence/sha256.txt
python3 inspect_package.py | diff - evidence/metadata.json
python3 summarize.py | diff - evidence/summary.txt
bash offline.sh
bash offline.sh software
```
