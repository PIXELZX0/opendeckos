# OpenDeckOS 로드맵

범례: ✅ 완료 · 🟡 구현했으나 실기기/실환경 미검증 · ⬜ 예정

## Phase 1 — 데스크톱 클라이언트 (현재 단계)
> **개발 기기: Mirabox 보유, Elgato 없음.** 실기기 검증은 Mirabox를 기준으로 하고, Elgato 드라이버는 문서 기반 구현이라 커뮤니티 검증에 의존한다.

| 항목 | 상태 |
|---|---|
| Rust 코어 (프로필, 액션 엔진, 호스트, 핫플러그 하드웨어 루프) | ✅ 테스트 통과 |
| Elgato 드라이버 (Original, V2, MK.2, Mini, XL, +, + XL, Neo, Studio, Pedal) | 🟡 패킷 단위 테스트만 |
| 버튼·LCD·다이얼 구분 표시, 접속 중일 때만 Remote deck 표시 | 🟡 실기기·폰 미검증 |
| Mirabox HSV293S 드라이버 | ✅ 실기기 검증 (표시·입력·페이지 전환). 오른쪽 세로 띠(보조 화면, 슬롯 15~17 버튼)는 미지원 |
| Mirabox N3 등 다른 모델 | 🟡 실험적 (기기 없음, 커뮤니티 정보 기반) |
| 기기 진단 도구 (`opendeckd --list-hid / --probe / --test-pattern`) | ✅ |
| 액션: URL 열기, 명령 실행, 페이지 전환 | ✅ |
| 액션: 단축키 (macOS/Windows, enigo) | 🟡 두 타깃 컴파일 확인, 실동작 미검증 |
| 한글/유니코드 키 라벨 (내장 NanumGothic + 시스템 폰트 글자별 폴백) | ✅ 렌더링 테스트, 실기기 표시 확인 |
| 프로필 검증·원자적 저장 | ✅ |
| 웹 프로필 편집기 (`/editor`, 로컬 전용 쓰기) | ✅ API 검증 |
| 헤드리스 호스트 `opendeckd` | ✅ |
| GPUI 네이티브 편집기 (페이지, 검색, 키 편집, 한글 IME 입력) | 🟡 Linux·macOS(Apple Silicon)에서 빌드 확인. 실행 화면과 Windows 미확인 |
| 페이지: 추가/삭제/이동/이름 변경, 다음·이전 페이지 액션, 링크 자동 보정 | ✅ 단위 테스트 |
| 세로 띠 키(슬롯 15~17) | 🟡 표시 확인, 입력 미확인 |

**Phase 1 종료 조건**: macOS·Windows에서 GPUI 앱 빌드/실행. (Mirabox 실기기 검증은 Linux에서 완료. 남은 것: 세로 띠 보조 화면, 밝기/절전 동작 확인)

## Phase 2 — 모바일 앱 (iOS / iPadOS / Android) — 계획
현재 상태: 폰 브라우저에서 웹 원격 덱(`http://<PC>:7878`, `OPENDECK_LAN=1`)을 바로 쓸 수 있다. `ios/`에는 키 격자 원격 덱(SwiftUI, Xcode 프로젝트 포함)이 있고 실기기 접속은 미검증. Android 앱은 없다.

**원칙**: 앱은 원격 덱일 뿐이며 동작 정의는 호스트에만 둔다. 덱 화면은 **연결된 동안에만** 표시한다.

| 단계 | 내용 | 완료 기준 |
|---|---|---|
| M1 프로토콜 | ⬜ `state`에 다이얼·LCD 배치 추가(원격 덱 프로필에도 다이얼 허용), 누름/뗌 분리 전송 | 코어 테스트, 웹 원격 덱에서 버튼·LCD·다이얼 구분 |
| M2 iOS | ⬜ 끊기면 연결 화면으로, 세로 띠·LCD·다이얼 표시 | Xcode 빌드, 실기기 접속 |
| M3 Android | ⬜ `android/` 앱 (진동, 화면 켜짐 유지) | 디버그 APK, 실기기 접속 |
| M4 페어링 | ⬜ QR 코드(주소+토큰), mDNS 자동 발견, Keychain/Keystore 저장 | 주소 입력 없이 연결 |
| M5 보안 | ⬜ TLS(wss) + 인증서 고정, 토큰 회전 | 평문 접속 거부 |
| M6 배포 | ⬜ TestFlight, Play 내부 테스트 | 설치 링크 |

**열린 결정**: Android를 네이티브(Compose)로 할지, 웹 원격 덱을 감싼 WebView로 시작할지. WebView가 빠르지만 QR·mDNS·Keystore는 네이티브 코드가 필요하다.

## Phase 3 — 기기 확장
- 🟡 Ajazz AKP03/05/153/815, Mirabox N3/N4, Soomfon·Redragon 등 모델 표 (키 순서·이미지 방향·다이얼). 실기기 미검증
- 🟡 Ulanzi D200 드라이버 (ZIP 페이지 업로드). 실기기 미검증
- ✅ Ulanzi AU05 Vibe Key: TEA 암호화 벤더 채널 + 핸드셰이크·하트비트·훅 모드. 키 3·노브 실기기 확인 (macOS)
- ⬜ AKP05/N4 다이얼 화면·터치바 이미지
- ⬜ Elgato는 실기기 보유자 피드백으로 검증 (직접 테스트 불가)
- ⬜ Elgato Studio 다이얼 링 LED, + XL 화면 방향 실기기 확인
- ⬜ 기기 정의를 `devices.json`으로 외부화 (코드 수정 없이 모델 추가)

## Phase 4 — 사용성
- 🟡 앱 포커스 시 페이지 자동 전환 (macOS lsappinfo / Windows / Linux X11 xdotool). 단위 테스트, Windows는 컴파일만 확인
- ⬜ 폴더/중첩 페이지, 다중 프로필
- ⬜ 멀티 액션(순차 실행), 토글/상태 아이콘, 키 길게 누르기
- ⬜ 트레이/메뉴바, 로그인 시 자동 시작
- ⬜ 프로필 가져오기/내보내기, 아이콘 팩

## Phase 5 — 생태계
- 🟡 Elgato Stream Deck SDK 플러그인 호환 (Node/네이티브, Property Inspector는 브라우저). 공식 SDK 테스트 플러그인으로 검증, 실제 마켓 플러그인은 미검증
- ⬜ 다이얼/터치 동작, 멀티 액션, 플러그인 리소스, 설정 화면 앱 내장(webview)
- ⬜ 서명·공증된 설치 파일 (macOS notarization, Windows 서명), 자동 업데이트
- ⬜ 문서 사이트, 기기 호환성 표

## 알려진 위험
- GPUI API는 버전별 변동이 커서 0.2.x에 고정. 업그레이드는 별도 작업.
- macOS는 접근성 권한(단축키 전송)과 입력 모니터링 권한이 필요할 수 있음.
- 서드파티 덱 프로토콜은 비공식 문서 기반이라 펌웨어별로 달라질 수 있음.
