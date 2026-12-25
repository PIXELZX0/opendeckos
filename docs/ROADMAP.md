# OpenDeckOS 로드맵

범례: ✅ 완료 · 🟡 구현했으나 실기기/실환경 미검증 · ⬜ 예정

## Phase 1 — 데스크톱 클라이언트 (현재 단계)
> **개발 기기: Mirabox 보유, Elgato 없음.** 실기기 검증은 Mirabox를 기준으로 하고, Elgato 드라이버는 문서 기반 구현이라 커뮤니티 검증에 의존한다.

| 항목 | 상태 |
|---|---|
| Rust 코어 (프로필, 액션 엔진, 호스트, 핫플러그 하드웨어 루프) | ✅ 테스트 통과 |
| Elgato 드라이버 (Original, V2, MK.2, Mini, XL, +, + XL, Neo, Pedal, Studio) | 🟡 패킷 단위 테스트만 |
| 버튼·LCD·다이얼 구분 표시 (GPUI 편집기, 웹 편집기, 웹 원격 덱), 접속 중일 때만 Remote Deck 표시 | 🟡 실기기·폰 미검증 |
| Mirabox HSV293S 드라이버 | ✅ 실기기 검증 (표시·입력·페이지 전환). 오른쪽 세로 띠(보조 화면, 슬롯 15~17 버튼)는 미지원 |
| Mirabox N3 등 다른 모델 | 🟡 실험적 (기기 없음, 커뮤니티 정보 기반) |
| 기기 진단 도구 (`opendeckd --list-hid / --probe / --test-pattern`) | ✅ |
| 액션: URL 열기, 명령 실행, 페이지 전환 | ✅ |
| 액션: 단축키 (macOS/Windows, enigo) | 🟡 두 타깃 컴파일 확인, 실동작 미검증 |
| 한글/유니코드 키 라벨 (내장 NanumGothic + 시스템 폰트 글자별 폴백) | ✅ 렌더링 테스트, 실기기 표시 확인 |
| 프로필 검증·원자적 저장 | ✅ |
| 웹 프로필 편집기 (`/editor`, 로컬 전용 쓰기) | ✅ API 검증 |
| 헤드리스 호스트 `opendeckd` | ✅ |
| GPUI 네이티브 편집기 (페이지, 검색, 키 편집, 한글 IME 입력) | 🟡 Linux에서 컴파일 확인. macOS/Windows 미확인 |
| 페이지: 추가/삭제/이동/이름 변경, 다음·이전 페이지 액션, 링크 자동 보정 | ✅ 단위 테스트 |
| 세로 띠 키(슬롯 15~17) | 🟡 표시 확인, 입력 미확인 |

**Phase 1 종료 조건**: macOS·Windows에서 GPUI 앱 빌드/실행. (Mirabox 실기기 검증은 Linux에서 완료. 남은 것: 세로 띠 보조 화면, 밝기/절전 동작 확인)

## Phase 2 — 모바일 앱 (iOS / iPadOS / Android) — 계획
현재 상태: 폰 브라우저에서 웹 원격 덱(`http://<PC>:7878`)을 바로 쓸 수 있다. `ios/`에는 키 격자만 있는 SwiftUI 초안이 있고(빌드 미검증), Android 앱은 없다.

**원칙**: 앱은 원격 덱일 뿐이며 동작 정의는 호스트에만 둔다. 프로토콜은 웹 원격 덱과 동일하다.
- 호스트 → 앱 `state`: `cols, rows, strip, strip_touch, dials, lcd, page, page_name, keys[], knobs[], devices[]`
- 앱 → 호스트: `{"type":"press","key":n}`, `{"type":"dial","dial":n}`, `{"type":"dial","dial":n,"turn":±k}`, `{"type":"page","delta":±1}`
- 화면: 버튼(둥근 사각형), LCD(검은 화면, 탭·스와이프), 다이얼(원형 노브, 드래그 회전·탭 누르기)
- 덱 화면은 **연결된 동안에만** 표시하고, 끊기면 연결 화면으로 돌아가 자동 재시도

| 단계 | 내용 | 완료 기준 |
|---|---|---|
| M1 iOS | ⬜ 기존 SwiftUI 초안에 LCD·다이얼·세로 띠 추가, 연결 중에만 덱 표시 | macOS의 Xcode에서 빌드, 단위 테스트, 실기기 접속 |
| M2 Android | ⬜ `android/`에 Kotlin + Jetpack Compose 앱 (OkHttp WebSocket, 진동, 화면 켜짐 유지) | 디버그 APK 빌드, 실기기 접속 |
| M3 페어링 | ⬜ QR 코드(주소+토큰), mDNS 자동 발견, 토큰은 Keychain/Keystore 저장 | 주소 입력 없이 연결 |
| M4 보안 | ⬜ TLS(wss) + 인증서 고정, 토큰 회전 | 평문 접속 거부 |
| M5 배포 | ⬜ TestFlight, Play 내부 테스트 | 설치 링크 |

**빌드 환경**: iOS는 macOS + Xcode 15 이상이 필요(현재 Linux 개발 기기에서는 불가). Android는 Orange Pi에 SDK와 aapt2(qemu) 설정이 있어 빌드 가능할 것으로 보이나 이 프로젝트로는 확인 전.
**열린 결정**: Android를 네이티브(Compose)로 할지, 웹 원격 덱을 감싼 WebView로 시작할지. WebView가 빠르지만 QR·mDNS·Keystore는 네이티브 코드가 필요하다.

- ⬜ (이후) iPad 가로 레이아웃, 위젯/Shortcuts 연동

## Phase 3 — 기기 확장
- ⬜ Mirabox 외 모델(N3/N4/HSV293S 등) 추가, 모델별 키 순서·이미지 방향 테이블
- ⬜ Elgato는 실기기 보유자 피드백으로 검증 (직접 테스트 불가)
- ⬜ Ulanzi D200 등 (프로토콜 분석부터)
- ⬜ Elgato Studio 다이얼 링 LED, + XL 실기기 방향 확인
- ⬜ 기기 정의를 `devices.json`으로 외부화 (코드 수정 없이 모델 추가)

## Phase 4 — 사용성
- ⬜ 폴더/중첩 페이지, 다중 프로필, 앱 포커스 시 자동 전환
- ⬜ 멀티 액션(순차 실행), 토글/상태 아이콘, 키 길게 누르기
- ⬜ 트레이/메뉴바, 로그인 시 자동 시작
- ⬜ 프로필 가져오기/내보내기, 아이콘 팩

## Phase 5 — 생태계
- ⬜ 플러그인 API (OBS, 스마트홈, 미디어 컨트롤 등)
- ⬜ 서명·공증된 설치 파일 (macOS notarization, Windows 서명), 자동 업데이트
- ⬜ 문서 사이트, 기기 호환성 표

## 알려진 위험
- GPUI API는 버전별 변동이 커서 0.2.x에 고정. 업그레이드는 별도 작업.
- macOS는 접근성 권한(단축키 전송)과 입력 모니터링 권한이 필요할 수 있음.
- 서드파티 덱 프로토콜은 비공식 문서 기반이라 펌웨어별로 달라질 수 있음.
