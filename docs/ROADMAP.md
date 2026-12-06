# OpenDeckOS 로드맵

범례: ✅ 완료 · 🟡 구현했으나 실기기/실환경 미검증 · ⬜ 예정

## Phase 1 — 데스크톱 클라이언트 (현재 단계)
> **개발 기기: Mirabox 보유, Elgato 없음.** 실기기 검증은 Mirabox를 기준으로 하고, Elgato 드라이버는 문서 기반 구현이라 커뮤니티 검증에 의존한다.

| 항목 | 상태 |
|---|---|
| Rust 코어 (프로필, 액션 엔진, 호스트, 핫플러그 하드웨어 루프) | ✅ 테스트 통과 |
| Elgato Stream Deck V2 / MK.2 / XL / XL V2 드라이버 | 🟡 패킷 단위 테스트만 |
| Mirabox / Ajazz 드라이버 | 🟡 실험적. **최우선 검증 대상**: `--list-hid` → `--probe` → `--test-pattern` 순으로 USB ID, 키 매핑, 이미지 방향 확정 |
| 기기 진단 도구 (`opendeckd --list-hid / --probe / --test-pattern`) | ✅ |
| 액션: URL 열기, 명령 실행, 페이지 전환 | ✅ |
| 액션: 단축키 (macOS/Windows, enigo) | 🟡 두 타깃 컴파일 확인, 실동작 미검증 |
| 한글/유니코드 키 라벨 (시스템 폰트, 없으면 비트맵 폴백) | 🟡 |
| 프로필 검증·원자적 저장 | ✅ |
| 웹 프로필 편집기 (`/editor`, 로컬 전용 쓰기) | ✅ API 검증 |
| 헤드리스 호스트 `opendeckd` | ✅ |
| GPUI 데스크톱 앱 (가상 덱 + 편집기 열기) | 🟡 **미컴파일**: 이 개발 환경에서 gpui 하위 의존성 `xattr`가 빌드 실패. macOS/Windows에서 `cargo run -p opendeckos`로 첫 빌드 확인 필요 |

**Phase 1 종료 조건**: macOS·Windows에서 GPUI 앱 빌드/실행, Mirabox 실기기에서 키 입력·이미지 표시·밝기 확인.

## Phase 2 — iOS / iPadOS 클라이언트
- 🟡 SwiftUI 원격 덱 (`ios/`) 작성됨, Xcode 빌드 미검증
- ⬜ Bonjour/mDNS로 호스트 자동 발견 (주소 수동 입력 제거)
- ⬜ QR 코드로 주소+토큰 페어링
- ⬜ TLS(wss) + 인증서 고정, 토큰 회전
- ⬜ iPad 가로 화면 레이아웃·여러 페이지 스와이프, 위젯/Shortcuts 연동
- ⬜ TestFlight 배포

## Phase 3 — 기기 확장
- ⬜ Mirabox 외 모델(N3/N4/HSV293S 등) 추가, 모델별 키 순서·이미지 방향 테이블
- ⬜ Elgato는 실기기 보유자 피드백으로 검증 (직접 테스트 불가)
- ⬜ Ulanzi D200 등 (프로토콜 분석부터)
- ⬜ Elgato Original(v1, BMP), Mini, Pedal, Neo, Plus (다이얼·터치 스트립)
- ⬜ 기기 정의를 `devices.json`으로 외부화 (코드 수정 없이 모델 추가)

## Phase 4 — 사용성
- ⬜ GPUI 네이티브 프로필 편집기 (웹 편집기 대체)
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
