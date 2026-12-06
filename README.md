# OpenDeckOS

Stream Deck 호환 장치(Elgato, Mirabox 등)를 쓰는 오픈소스 컨트롤러. macOS · Windows (GPUI 네이티브 앱) · iOS · iPadOS (원격 덱).

## 구조
| 경로 | 역할 |
|---|---|
| `core/` | Rust 코어: 기기 드라이버, 프로필, 액션, WebSocket 브리지, `opendeckd` 헤드리스 호스트 |
| `ui/` | 웹 원격 덱(`index.html`)과 프로필 편집기(`editor.html`) |
| `ios/` | SwiftUI 네이티브 클라이언트 (iPhone/iPad 원격 덱, XcodeGen) |
| `app/` | GPUI 데스크톱 앱 (macOS/Windows): 가상 덱 창 + 장치 구동 + 원격 서버 내장 |

## 플랫폼 동작 방식
- **macOS / Windows**: GPUI 앱이 USB HID로 덱을 직접 구동하고 가상 덱 창도 제공.
- **iOS / iPadOS**: GPUI는 iOS를 지원하지 않고, iOS는 서드파티 USB HID 접근도 불가. 그래서
  `ios/`의 **SwiftUI 앱**이 데스크톱 호스트에 WebSocket으로 접속하는 **원격 덱**으로 동작
  (주소 + 페어링 토큰 입력). 앱 없이 Safari로 `http://<PC주소>:7878`을 열어도 같은 UI 사용 가능.

## 지원 기기
| 기기 | 상태 |
|---|---|
| Elgato Stream Deck V2 / MK.2 / XL / XL V2 | 구현 (패킷 인코딩 단위 테스트만. 개발자에게 Elgato 기기가 없어 실기기 검증 불가) |
| Mirabox / Ajazz 계열 (HSV293S, N3) | **실험적**: 커뮤니티 문서 기반, USB ID·키 순서 미검증 (`core/src/device/mirabox.rs`의 `MODELS` 수정) |
| Ulanzi (D200 등) | 미구현 (프로토콜 다름, 드라이버 추가 필요) |
| Elgato Original(v1)/Mini/Plus/Neo/Pedal | 미구현 |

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

## 실행
```sh
cargo test                              # 코어 테스트
cargo run --bin opendeckd               # 호스트 (127.0.0.1:7878)
cargo run --bin opendeckd -- --lan      # iPhone/iPad 접속 허용 (토큰 필수)
cd ios && xcodegen && open OpenDeckOS.xcodeproj   # iOS/iPadOS (macOS + Xcode 15+ 필요)
cargo run -p opendeckos                 # GPUI 데스크톱 앱 (OPENDECK_LAN=1 로 iPhone/iPad 허용)
```
프로필: `~/.opendeckos/profile.json` (액션: `open_url`, `hotkey`, `run`, `page`) · 편집기: `http://127.0.0.1:7878/editor?token=…` (앱의 "Edit profile…" 버튼). 페어링 토큰: `~/.opendeckos/token`.

## 보안
- 기본은 루프백만 수신. `--lan`일 때도 토큰 없으면 WebSocket 거부.
- 원격 클라이언트는 키 번호만 보내며, 실행될 명령은 호스트의 프로필에서만 결정.
- `open_url`은 http/https/mailto만 허용.
- 현재 WebSocket은 평문(ws://): 신뢰하는 LAN에서만 사용.

## 한계 / 다음 단계
- 키 라벨은 시스템 폰트(맑은 고딕, Apple SD Gothic Neo 등)로 그림. 폰트를 못 찾으면 ASCII 비트맵으로 폴백.
- 프로필 편집(쓰기)은 보안상 로컬(loopback)에서만 허용. 편집은 셸 명령 정의를 포함하기 때문.
- 다이얼/터치스트립, 플러그인 등은 [로드맵](docs/ROADMAP.md) 참고.
- `app/`(GPUI)은 아직 **컴파일 검증 전**: 이 환경에서 gpui의 하위 의존성 `xattr`가 빌드 실패. macOS/Windows에서 확인 필요. 로드맵: `docs/ROADMAP.md`.
- `ios/`는 Swift 툴체인이 없는 Linux에서 작성해 **컴파일·실행 검증을 못 함**. Xcode에서 첫 빌드 시 오류가 날 수 있음.
