# OpenDeckOS

Stream Deck 호환 장치(Elgato, Mirabox 등)를 쓰는 오픈소스 컨트롤러. macOS · Windows (GPUI 네이티브 앱) · iOS · iPadOS (원격 덱).

## 구조
| 경로 | 역할 |
|---|---|
| `core/` | Rust 코어: 기기 드라이버, 프로필, 액션, WebSocket 브리지, `opendeckd` 헤드리스 호스트 |
| `ui/` | 웹 원격 덱(`index.html`)과 프로필 편집기(`editor.html`) |
| `ios/` | SwiftUI 네이티브 클라이언트 (iPhone/iPad 원격 덱, XcodeGen) |
| `app/` | GPUI 데스크톱 앱 (macOS/Windows/Linux): 네이티브 프로필 편집기(페이지·검색·키 편집) + 장치 구동 + 원격 서버 내장 |

## 플랫폼 동작 방식
- **macOS / Windows**: GPUI 앱이 USB HID로 덱을 직접 구동하고 가상 덱 창도 제공.
- **iOS / iPadOS**: GPUI는 iOS를 지원하지 않고, iOS는 서드파티 USB HID 접근도 불가. 그래서
  `ios/`의 **SwiftUI 앱**이 데스크톱 호스트에 WebSocket으로 접속하는 **원격 덱**으로 동작
  (주소 + 페어링 토큰 입력). 앱 없이 Safari로 `http://<PC주소>:7878`을 열어도 같은 UI 사용 가능.

## 지원 기기
| 기기 | 상태 |
|---|---|
| Elgato Stream Deck Original / V2 / MK.2 / Module | 구현, **실기기 미검증** (아래 Elgato 전체 동일: 패킷 단위 테스트만) |
| Elgato Stream Deck Mini / MK.2 / XL / XL V2 | 구현, 실기기 미검증 |
| Elgato Stream Deck + XL / Studio / Neo / Pedal | 구현, 실기기 미검증 (Studio 다이얼 링 LED는 미지원) |
| Mirabox HSV293S (`5548:6670`) | **실기기 검증됨** (아래 표). 입력은 눌림 이벤트만 |
| Mirabox N3 등 그 외 Mirabox/Ajazz | 실험적: USB ID·키 순서 미검증 (`core/src/device/mirabox.rs`의 `MODELS`) |
| Ulanzi (D200 등) | 미구현 (프로토콜 다름, 드라이버 추가 필요) |
| Elgato Stream Deck + (`0fd9:0084`) | 구현, **실기기 미검증** (키 8개, 다이얼 4개, 터치스트립) |

## 기기 배치와 다이얼
편집기(GPUI 앱 또는 `/editor`)에서 **기기 프리셋**을 고르면 격자·다이얼·LCD가 그 기기에 맞춰집니다. 프리셋을 고르지 않으면 키 번호가 기기와 어긋날 수 있습니다.
화면에서 버튼은 둥근 사각형, LCD(터치스트립·세로 띠)는 검은 테두리 화면, 다이얼은 원형 노브로 구분됩니다. Neo 터치 포인트는 비워 두면 이전/다음 페이지입니다.
- 다이얼: 누르기, 왼쪽·오른쪽 돌리기(한 칸마다 1회 실행)에 각각 동작 지정. 라벨·색·아이콘은 위쪽 터치스트립 칸에 표시.
- 터치스트립: 칸을 탭(길게 누르기 포함)하면 해당 다이얼의 누르기 동작, 좌우로 밀면 페이지 전환.
- 원격 덱에서는 노브를 끌면 회전, 탭하면 누르기입니다(⟲ ⟳ 버튼도 가능).
- 원격 덱 화면은 호스트에 연결된 동안에만 표시되고, 데스크톱 앱의 "Remote Deck" 표시도 실제 접속이 있을 때만 나타납니다.
- 실기기가 없어 검증하지 못했습니다. `opendeckd --test-pattern 0fd9:0084`로 확인 후 알려주세요.

## Mirabox 연결 확인 절차
Mirabox는 모델마다 USB ID가 달라 아직 맞추는 단계입니다. 장치를 연결하고 순서대로 실행하세요.
```sh
cargo run --bin opendeckd -- --list-hid            # 1) VID:PID 확인 (제품명으로 Mirabox 찾기)
cargo run --bin opendeckd -- --probe 5548:6670     # 2) 키를 눌러 원시 리포트 확인 (VID:PID는 1번 결과로)
cargo run --bin opendeckd -- --test-pattern 5548:6670   # 3) 모든 키에 번호 표시: 1..N, 좌→우·위→아래, 정방향이어야 함
```
목록에 있는데 driver가 `-`이면 `core/src/device/mirabox.rs`의 `MODELS`에 ID·키 배열·이미지 크기를 추가합니다.
Linux는 udev 규칙(hidraw 권한), macOS는 입력 모니터링 권한이 필요할 수 있습니다.
**결과(1~3번 출력과 화면 모습)를 알려주시면 드라이버를 실제 기기에 맞게 고칩니다.**

## Mirabox HSV293S (5548:6670) 검증 현황
| 항목 | 결과 |
|---|---|
| 키 15개(5x3) 이미지 표시 | 확인 (Orange Pi 4 Pro, libusb) |
| 이미지 형식 | 85x85 JPEG, 회전 270° (= Rot90 + 상하좌우 반전) |
| 키 번호 | 하드웨어 슬롯은 열이 오른쪽→왼쪽, 위→아래. 슬롯 12가 왼쪽 위, 0이 오른쪽 위 |
| 입력 형식 | `ACK`(41 43 4b)로 시작, 9번 바이트가 1부터 시작하는 슬롯. v1은 눌림만 보고하고 뗌 이벤트 없음 |
| 오른쪽 세로 띠(슬롯 15~17) | 이미지 표시 확인. 프로필의 `strip: 3`으로 켜면 격자 뒤의 추가 키 `15~17`로 동작 (입력은 확인 전) |
| 키 입력 수신 | 확인. 단, Orange Pi 4 Pro의 **일부 USB 포트(허브 경유)에서는** 키를 누르면 IN 읽기가 `Io` 오류 후 장치가 재열거됨. 다른 포트에서는 정상 |
| 호스트 end-to-end (장치 인식 → 키 입력 → 동작 실행 → 페이지 전환 → 화면 갱신) | 확인 (15키 위치 전부, 한글 라벨 키 포함) |
| 한글 라벨 | 내장 폰트(NanumGothic, OFL)로 렌더링. 시스템 폰트가 없어도 동작 |

Linux 커널에 `CONFIG_HIDRAW`가 없으면 hidapi 기본 백엔드가 장치를 못 봅니다. 이 프로젝트는 Linux에서 libusb 백엔드를 쓰며, `packaging/linux/99-opendeckos.rules` udev 규칙이 필요합니다.

프로토콜은 [opendeck-akp153](https://github.com/4ndv/opendeck-akp153)과 `mirajazz`(MPL-2.0)의 공개 소스를 참고해 직접 구현했습니다.

## 실행
```sh
cargo test                              # 코어 테스트
cargo run --bin opendeckd               # 호스트 (127.0.0.1:7878)
cargo run --bin opendeckd -- --lan      # iPhone/iPad 접속 허용 (토큰 필수)
cd ios && xcodegen && open OpenDeckOS.xcodeproj   # iOS/iPadOS (macOS + Xcode 15+ 필요)
cargo run -p opendeckos                 # GPUI 데스크톱 앱 (OPENDECK_LAN=1 로 iPhone/iPad 허용)
```
프로필: `~/.opendeckos/profile.json` (액션: `open_url`, `hotkey`, `run`, `page`, `next_page`, `prev_page`; `strip`: 세로 띠 키 개수) · 편집기: `http://127.0.0.1:7878/editor?token=…` (앱의 "Edit profile…" 버튼). 페어링 토큰: `~/.opendeckos/token`.

## 보안
- 기본은 루프백만 수신. `--lan`일 때도 토큰 없으면 WebSocket 거부.
- 원격 클라이언트는 키 번호만 보내며, 실행될 명령은 호스트의 프로필에서만 결정.
- `open_url`은 http/https/mailto만 허용.
- 현재 WebSocket은 평문(ws://): 신뢰하는 LAN에서만 사용.

## 한계 / 다음 단계
- 키 라벨은 시스템 폰트(맑은 고딕, Apple SD Gothic Neo 등)로 그림. 폰트를 못 찾으면 ASCII 비트맵으로 폴백.
- 프로필 편집(쓰기)은 보안상 로컬(loopback)에서만 허용. 편집은 셸 명령 정의를 포함하기 때문.
- 플러그인 등은 [로드맵](docs/ROADMAP.md) 참고.
- `app/`(GPUI)은 아직 **컴파일 검증 전**: 이 환경에서 gpui의 하위 의존성 `xattr`가 빌드 실패. macOS/Windows에서 확인 필요. 로드맵: `docs/ROADMAP.md`.
- `ios/`는 Swift 툴체인이 없는 Linux에서 작성해 **컴파일·실행 검증을 못 함**. Xcode에서 첫 빌드 시 오류가 날 수 있음.

## 편집기 (GPUI)
`cargo run -p opendeckos` 로 열립니다. 왼쪽에서 페이지 추가/삭제/순서 변경/이름 변경, 위쪽 검색창으로 **모든 페이지의 라벨·동작·페이지명 검색** 후 클릭하면 해당 키로 이동합니다.
가운데 격자에서 키를 선택하면 오른쪽에서 라벨(한글 IME 입력 지원)·색·아이콘·동작을 편집합니다. **Save**를 눌러야 장치에 반영되고 검증 오류는 상단에 표시됩니다.
페이지 삭제·이동 시 다른 키의 "페이지 이동" 링크는 같은 페이지를 가리키도록 자동 보정됩니다.

## 개발 메모: 메모리가 적은 PC에서 빌드
GPUI 앱(`-p opendeckos`)은 의존성이 매우 커서 RAM 12GB급 보드에서 컴파일 중 메모리가 바닥날 수 있습니다
(실제로 OOM killer가 같은 세션의 다른 프로그램을 종료한 적이 있음). 이럴 땐 `scripts/lowmem-cargo.sh build -p opendeckos`를 쓰세요
(병렬 2개, 빌드가 OOM 1순위 희생자). 코어(`cargo test`)는 가볍습니다.
