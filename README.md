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
| Elgato Stream Deck V2 / MK.2 / XL / XL V2 | 구현 (패킷 인코딩 단위 테스트만. 개발자에게 Elgato 기기가 없어 실기기 검증 불가) |
| Mirabox HSV293S (`5548:6670`) | **실기기 검증됨** (아래 표). 입력은 눌림 이벤트만 |
| Ajazz AKP153/E/R (+rev2), AKP815 | 실험적 (HSV293S와 같은 계열, 커뮤니티 드라이버 기반) |
| Ajazz AKP03/E/R (+rev2), Mirabox N3/N3EN | 실험적: 표시 키 6 + 일반 버튼 3 + 다이얼 3 |
| Ajazz AKP05/E/E Pro/CN Pro, Mirabox N4/N4E/N4 Pro, VSDInside N4, Soomfon CN003, Redragon SS552, Mars Gaming MSD-Pro, Streonor S10 Pro | 실험적: 표시 키 10(5x2) + 다이얼 4. 다이얼 화면·터치바 표시는 아직 없음(터치 구간은 다이얼 누름으로 동작) |
| Ulanzi D200 (`2207:0019`) | 실험적: 13키(5x3, 오른쪽 아래 2칸은 시계 창). 페이지를 ZIP으로 통째 전송 |
| Ulanzi AU05 Vibe Key (`fff1:00dd`) | **실기기 검증됨** (macOS): 키 3 + 노브(왼쪽·누름·오른쪽). 프로필은 `cols 3 · rows 1 · strip 3`. Ulanzi Studio와 동시에 쓰지 마세요(둘 다 키를 받음). OpenDeckOS를 끄면 1초 안에 기기 자체 단축키로 돌아갑니다 |
| Elgato Original(v1)/Mini/Plus/Neo/Pedal | 미구현 |

## Mirabox 연결 확인 절차
Mirabox는 모델마다 USB ID가 달라 아직 맞추는 단계입니다. 장치를 연결하고 순서대로 실행하세요.
```sh
cargo run --bin opendeckd -- --list-hid            # 1) VID:PID 확인 (제품명으로 Mirabox 찾기)
cargo run --bin opendeckd -- --probe 5548:6670     # 2) 키를 눌러 원시 리포트 확인 (VID:PID는 1번 결과로)
cargo run --bin opendeckd -- --test-pattern 5548:6670   # 3) 모든 키에 번호 표시: 1..N, 좌→우·위→아래, 정방향이어야 함
```
다이얼은 세로 띠 키(`strip`)로 매핑됩니다. 격자 뒤에 일반 버튼, 그다음 다이얼마다 3칸 `[왼쪽 회전, 누름, 오른쪽 회전]` 순서입니다.
예: AKP05는 `cols 5 · rows 2 · strip 12`, AKP03은 `cols 3 · rows 2 · strip 12`(버튼 3 + 다이얼 3×3)로 설정하세요.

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

## 앱별 페이지
페이지마다 "이 페이지를 자동으로 띄울 앱"을 적으면(쉼표 구분), 그 앱이 앞으로 오면 덱이 해당 페이지로 바뀌고 다른 앱으로 가면 원래 보던 페이지로 돌아갑니다.
- macOS: 앱 이름 또는 번들 ID (`Safari`, `com.microsoft.VSCode`) — `lsappinfo` 사용, 추가 권한 불필요
- Windows: 실행 파일 이름 (`code.exe` 또는 `code`)
- Linux: X11에서 `xdotool`이 있으면 프로세스 이름 (Wayland 미지원)

## 실행
```sh
cargo test                              # 코어 테스트
cargo run --bin opendeckd               # 호스트 (127.0.0.1:7878)
cargo run --bin opendeckd -- --lan      # iPhone/iPad 접속 허용 (토큰 필수)
cd ios && xcodegen && open OpenDeckOS.xcodeproj   # iOS/iPadOS (macOS + Xcode 15+ 필요)
cargo run -p opendeckos                 # GPUI 데스크톱 앱 (OPENDECK_LAN=1 로 iPhone/iPad 허용)
scripts/bundle-macos.sh                 # 아이콘 포함 target/release/OpenDeckOS.app 생성 (macOS; cargo run 때도 Dock 아이콘 표시)
```
프로필: 기기마다 따로 `~/.opendeckos/devices/<모델>.json` (처음 연결 시 생성: 기본 프로필과 격자가 같으면 그것을 복사, 아니면 기기 모양의 빈 프로필). `~/.opendeckos/profile.json`은 iPhone/iPad 원격 덱용 기본 프로필. 같은 모델 두 대는 프로필을 공유합니다.
액션: `open_url`, `open_app`, `hotkey`, `run`, `page`, `next_page`, `prev_page`, `page_indicator`, `clock`, `date`; `strip`: 세로 띠 키 개수. · 편집기: `http://127.0.0.1:7878/editor?token=…` (앱의 "Edit profile…" 버튼). 페어링 토큰: `~/.opendeckos/token`.

## 보안
- 기본은 루프백만 수신. `--lan`일 때도 토큰 없으면 WebSocket 거부.
- 원격 클라이언트는 키 번호만 보내며, 실행될 명령은 호스트의 프로필에서만 결정.
- `open_url`은 http/https/mailto만 허용.
- 현재 WebSocket은 평문(ws://): 신뢰하는 LAN에서만 사용.

## 한계 / 다음 단계
- 키 라벨은 시스템 폰트(맑은 고딕, Apple SD Gothic Neo 등)로 그림. 폰트를 못 찾으면 ASCII 비트맵으로 폴백.
- 프로필 편집(쓰기)은 보안상 로컬(loopback)에서만 허용. 편집은 셸 명령 정의를 포함하기 때문.
- 다이얼/터치스트립, 플러그인 등은 [로드맵](docs/ROADMAP.md) 참고.
- `app/`(GPUI)은 macOS(Apple Silicon)에서 빌드 확인. 창 실행·조작과 Windows 빌드는 아직 미확인. 로드맵: `docs/ROADMAP.md`.
- `ios/`는 Swift 툴체인이 없는 Linux에서 작성해 **컴파일·실행 검증을 못 함**. Xcode에서 첫 빌드 시 오류가 날 수 있음.

## 기본 동작과 단축키
- **Open App**: 앱 이름(`Safari`) 또는 경로. 키 그림은 앱 아이콘(macOS; Windows는 아직 없음).
- **Website**: 키 그림은 사이트의 `apple-touch-icon.png` 또는 `favicon.ico`(시스템 `curl`로 받아 `~/.opendeckos/icon-cache/`에 저장). 이미지 경로를 직접 넣으면 그게 우선.
- **Media**: 재생/일시정지, 다음 곡, 이전 곡, 볼륨 업/다운, 음소거. 단축키 이름으로도 사용 가능: `playpause`, `nexttrack`, `prevtrack`, `volumeup`, `volumedown`, `mute`.
- **Page Indicator**: `현재 / 전체` 페이지와 페이지 이름 표시, 누르면 다음 페이지.
- **Display**(표시 전용, 눌러도 동작 없음): **Clock**(`23:01 Sun`, 분이 바뀌면 갱신), **Date**(`Dec 6 2026`).
- 기본 동작은 그림이 없으면 Stream Deck처럼 **동작별 색 타일 + 흰 아이콘**으로 그리고 제목은 아래에 표시(웹 파랑, 앱 보라, 미디어 분홍, 페이지 청록, 시계 주황 등). 배경색을 직접 고르면 그 색 위에 아이콘만 그림.
- **Hotkey**: `cmd+shift+4`, `ctrl+c`, `f1`–`f20` 등. macOS에서 한글 입력 중이어도 글자 키는 자판 위치로 보냄. macOS는 **손쉬운 사용(Accessibility) 권한** 필요(없으면 로그에 안내). `opendeckd --send-hotkey "cmd+n"`으로 확인 가능.

## 편집기 (GPUI)
`cargo run -p opendeckos` 로 열립니다. Stream Deck 앱과 같은 배치입니다.
- **가운데**: 장치 모양의 키 캔버스. 키에는 장치에 그려지는 그림이 그대로 보입니다(플러그인 아이콘·제목 포함). 키를 끌어 다른 칸에 놓으면 위치가 바뀝니다.
- 다이얼이 있는 기기는 실제 모양대로 노브(↺ 왼쪽 회전 · ● 누름 · ↻ 오른쪽 회전)로 그립니다. AU05는 키 3개 옆에 노브 1개, AKP05/N4는 키 아래 다이얼 4개.
- **왼쪽 위**: 기기 탭(연결된 기기 + Remote deck). 고른 기기의 프로필을 편집합니다. 처음엔 먼저 연결된 기기가 열립니다.
- **오른쪽**: 동작 목록(System, Media, Navigation, 설치된 플러그인별 분류). 검색 가능. 동작을 **키로 끌어다 놓거나**, 키를 선택한 뒤 동작을 클릭하면 배치됩니다.
- **아래**: 선택한 키 설정(제목·배경색·이미지, 동작별 값). 플러그인 동작은 "Open action settings"로 플러그인 설정 화면(Property Inspector)을 브라우저에서 엽니다.
- 캔버스 아래 `‹ • • ›`로 페이지 이동(장치도 같이 바뀜), `+ Page`, 이름 변경·순서·삭제, 세로 띠 키 수.
- 위쪽 검색창: **모든 페이지의 라벨·동작·페이지명 검색**.
- 변경은 **자동 저장**됩니다. 검증 오류는 상단에 표시되고 고칠 때까지 저장되지 않습니다.
페이지 삭제·이동 시 다른 키의 "페이지 이동" 링크는 같은 페이지를 가리키도록 자동 보정됩니다.

## Elgato Stream Deck 플러그인
Stream Deck SDK 플러그인(`*.sdPlugin`)을 그대로 실행합니다. 앱의 **Install plugin…** 또는
`opendeckd --install-plugin 파일.streamDeckPlugin`(폴더도 가능)으로 설치 → `~/.opendeckos/plugins/`.
- 실행: Node.js 플러그인(`CodePath`가 `.js` 또는 `Nodejs` 항목)은 시스템 `node`로 실행(`OPENDECK_NODE`로 경로 지정 가능), 네이티브 실행 파일은 직접 실행.
  **Node.js 설치 필요.** 예전 HTML 방식(`CodePath: *.html`) 플러그인은 미지원(목록에 경고 표시).
- 지원 이벤트: `willAppear/willDisappear`, `keyDown/keyUp`, `didReceiveSettings`, `didReceiveGlobalSettings`, `deviceDidConnect`,
  `propertyInspectorDidAppear/Disappear`, `sendToPlugin`; 명령: `setSettings/getSettings`, `setGlobalSettings/getGlobalSettings`,
  `setTitle`, `setImage`(PNG/JPEG/SVG data URL), `setState`, `showOk/showAlert`, `openUrl`, `logMessage`, `sendToPropertyInspector`.
- Stream Deck 7.1로 보고합니다(SDK v3 플러그인 요구사항). 다이얼/터치(`Encoder`) 동작, 멀티 액션, 프로필 전환, 리소스 저장은 아직 미지원.
- 플러그인 로그: `<플러그인 폴더>/logs/` 및 `~/.opendeckos/logs/<uuid>.log`. 전역 설정: `~/.opendeckos/plugin-settings/`.
- 검증: Elgato 공식 `@elgato/streamdeck` 3.0.7로 만든 테스트 플러그인으로 설치→키 입력→설정 저장→페이지 전환→설정 화면(헤드리스 Chrome)까지 확인.
- 보안: 플러그인은 로그인 사용자 권한으로 실행되는 프로그램입니다. 신뢰하는 플러그인만 설치하세요. SDK 소켓·설정 화면은 루프백 전용.

## 개발 메모: 메모리가 적은 PC에서 빌드
GPUI 앱(`-p opendeckos`)은 의존성이 매우 커서 RAM 12GB급 보드에서 컴파일 중 메모리가 바닥날 수 있습니다
(실제로 OOM killer가 같은 세션의 다른 프로그램을 종료한 적이 있음). 이럴 땐 `scripts/lowmem-cargo.sh build -p opendeckos`를 쓰세요
(병렬 2개, 빌드가 OOM 1순위 희생자). 코어(`cargo test`)는 가볍습니다.
