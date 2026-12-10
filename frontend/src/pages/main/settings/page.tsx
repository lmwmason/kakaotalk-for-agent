import { useNavigate } from '@solidjs/router';

import { logout } from '@/api';
import { destroy } from '@/api/client/client';

export const SettingsPage = () => {
  const navigate = useNavigate();

  const onLogout = async () => {
    if (!confirm('로그아웃할까요? 서버에 저장된 이 계정의 로그인 정보와 대화 캐시가 삭제됩니다.')) return;

    await logout();
    await destroy().catch(() => undefined);
    navigate('/login', { resolve: false, replace: true });
  };

  return (
    <div style="flex: 1; display: flex; flex-direction: column; gap: 16px; padding: 32px; color: #fff;">
      <h2>설정</h2>
      <p>이 브라우저 탭(슬롯)에 연결된 카카오 계정에서 로그아웃합니다.</p>
      <button
        type="button"
        data-testid="logout-button"
        style="align-self: flex-start; padding: 10px 20px; border-radius: 8px; border: 0; background: #c0392b; color: #fff; font: inherit; cursor: pointer;"
        onClick={onLogout}
      >
        로그아웃
      </button>
    </div>
  );
};
