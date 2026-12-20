# Windows 11 Pro 실험용 가상머신

Ubuntu 세션에서 실행한다. 실제 Windows가 설치된 물리 디스크, EFI 부팅 항목, 호스트 TPM을 VM에 연결하지 않는다. Windows의 시스템 드라이브는 새로 만든 80GiB QCOW2 한 개다. 이 용량은 게스트에서 보이는 최대치이며 리눅스 파일이 차지하는 공간은 실제 쓰기량에 따라 변한다.

## 실행과 종료

- KDE 앱 메뉴의 **Windows 11 Pro (가상머신)** 또는 프로젝트 루트의 `pc/vm/manage open`으로 실행한다. 이미 켜져 있으면 실행 중인 VM에 연결한다.
- 화면을 닫으면 VM은 계속 실행된다. 완전히 종료하려면 Windows 시작 메뉴에서 시스템 종료를 선택한다. 리눅스 로그아웃이나 재부팅 전에 VM을 먼저 종료한다.
- `pc/vm/manage status`는 실행 상태, 가상 장치, CPU와 메모리를 보여 준다. `systemctl --user status kakao-win11.service`에서 프로세스 상태를 확인할 수 있다.
- 뷰어에 입력이 잡혔을 때는 화면에 안내된 해제 단축키를 사용한다. 클립보드·파일 전송과 물리 USB 장치 공유는 구성하지 않았다.

## 구성

| 항목 | 설정 |
|---|---|
| 실행 환경 | QEMU/KVM, q35, 6 vCPU, 6 GiB RAM |
| 펌웨어 | OVMF Secure Boot, Microsoft 키를 포함한 전용 변수 파일 |
| 가상 TPM | swtpm 2.0, 전용 상태 폴더 |
| 네트워크 | 사용자 모드 NAT, e1000e, 포트 포워딩 없음 |
| 콘솔 | 계정 전용 Unix 소켓과 SPICE Remote Viewer |
| 데이터 경로 | `~/VMs/kakao-win11/` |
| 실험 도구 CD | LAB_TOOLS, 읽기 전용. 카카오톡 설치본과 Process Monitor, Microsoft 설명서 링크 |

리눅스에서 `du -h ~/VMs/kakao-win11/win11.qcow2`로 가상 디스크의 실제 점유량을 확인한다. 백업할 때는 게스트를 정상 종료하고 `win11.qcow2`, `uefi.fd`, `tpm/`, `id`를 같은 시점의 한 세트로 보관한다. 장치 암호화를 사용하면 복구 키를 별도로 안전하게 보관한다.

## 설치 및 업데이트

한국어 Windows 11 Pro 설치에 Microsoft 미디어 생성 도구의 소비자용 ESD를 사용한다. 설치 원본의 24H2는 [Microsoft 지원 기간](https://learn.microsoft.com/lifecycle/products/windows-11-home-and-pro)을 지났다. 이번 VM은 초기 설치 후 26H2로 업데이트했다. 게스트에서 `winver`를 실행해 현재 빌드를 확인할 수 있다. 제품 키와 Microsoft 계정은 설치 자동화 파일에 없으며 인증 상태는 게스트 설정에서 확인한다.

`manage install`은 최초의 빈 실험 디스크에만 쓰는 내부 설치 명령이다. 이 VM의 자동 설치 설정은 디스크 0에 새 파티션을 만들기 때문에 자동 설치 파일을 실물 PC나 다른 VM에 사용하지 않는다. 이번 설치에 사용한 ESD와 일회용 설치 ISO는 분리 후 삭제했다. 일상적인 실행은 `manage open`을 쓴다.


## 확인 기록

- 2026년 12월 19일에 Microsoft 소비자용 ESD의 SHA-1과 공식 카탈로그에 있는 값을 대조했다. 선택한 6번 이미지는 Windows 11 Pro, ko-KR, x64, 빌드 26100.4349였다. 이 빌드는 설치 원본 기준이다.
- Windows 설치 파일과 EFI 부팅 파일, 카카오톡과 Process Monitor의 서명을 검증했다. Microsoft 루트 인증서는 해당 파일 검증에만 사용했다.
- 새 VM의 UEFI에서 Windows Boot Manager 등록을 확인했다. 초기 부팅 후 설치 DVD를 분리했다. QEMU에서 확인한 장치 목록은 `~/VMs/kakao-win11/logs/active.json`에 보존했다.
- Windows 개인 계정 입력과 제품 정품 인증은 자동으로 처리하지 않았다. 카카오톡과 Process Monitor는 읽기 전용 CD에서 직접 실행할 수 있도록 준비했다.

## Windows 초기 설정

2026년 12월 19일에 한국어 Windows 11 Pro에서 로컬 계정으로 첫 로그인을 마쳤다. Microsoft 계정과 조직 디렉터리는 연결하지 않았다. Windows 설정에서 로컬 계정 표시를 확인했고 첫 로그인 당시 winver는 24H2, 26100.4349였다. 이 값은 이후 업데이트를 반영하지 않는다.

위치, 내 장치 찾기, 수동 입력 및 타이핑 개선, 맞춤형 제안과 광고 ID 사용을 선택하지 않았다. 진단 데이터는 필수 항목으로 한정했다. VM 콘솔은 기존 로컬 SPICE 소켓을 사용한다. 외부 로그인용 포트는 추가하지 않았다.

## 26H2 전환 기록

2026년 12월 19일에 Windows 업데이트에서 KB5127648과 .NET 보안 업데이트를 적용하고 VM을 재부팅했다. 24H2 빌드 26100.9711을 확인했다. 재검색 시 26H2 항목이 표시되지 않아 Microsoft의 [KB5121794](https://support.microsoft.com/en-us/servicing/os/windows-11/2026/09/kb5121794-feature-update-to-windows-11-version-26h2) x64 패키지를 Microsoft 다운로드 서버에서 받았다. 서명, 타임스탬프, 아키텍처와 대상 버전을 대조한 후 읽기 전용 가상 광학 드라이브에서 Windows 업데이트 독립 실행형 설치 관리자로 적용했다.

두 번째 VM 재부팅 뒤 Windows 11 Pro 26H2 빌드 26300.9711을 확인했다. 전환용 미디어는 분리했다. 패키지 서명 검증 로그와 버전 확인 화면은 `~/VMs/kakao-win11/updates/`에 보관한다.

26H2 전환 직후 정식 Windows 업데이트에서 12월 누적 업데이트 KB5143899와 .NET 보안 업데이트 KB5137299를 적용했다. 세 번째 VM 재부팅 뒤 `winver`에서 **Windows 11 Pro 26H2, OS 빌드 26300.10253**을 확인했다. 2026년 12월 19일 05시 40분 KST에 재검색한 Windows 업데이트는 최신 상태로 표시됐고 재시작 요청이 없었다. 확인 화면은 `~/VMs/kakao-win11/updates/winver-26H2-26300.10253.png`와 `~/VMs/kakao-win11/updates/windows-update-final.png`에 보관했다.
