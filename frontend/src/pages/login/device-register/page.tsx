import { useLocation, useNavigate } from '@solidjs/router';
import { Trans, useTransContext } from '@jellybrick/solid-i18next';
import { createSignal, onCleanup, Show } from 'solid-js';

import { Button } from '@/ui-common/button';
import { PasscodeTicket, registerDevice, requestPasscode } from '@/api';

import * as styles from './page.css';

import { ErrorTip } from '../_components/error-tip';

// Kakao's current flow: the server hands us a passcode, the user types it into KakaoTalk on
// their phone, and we poll until Kakao reports the device as registered. The gateway caps the
// number of polls per passcode, so this loop is bounded on both sides.
const POLL_INTERVAL_MS = 3000;
const NOT_APPROVED_YET = -100;

export const DeviceRegisterPage = () => {
  const [t] = useTransContext();
  const navigate = useNavigate();
  const location = useLocation<{ email?: string; password?: string; }>();
  const input = () => location.state;

  const [started, setStarted] = createSignal(false);
  const [ticket, setTicket] = createSignal<PasscodeTicket | null>(null);
  const [error, setError] = createSignal<string | null>(null);

  let timer: number | undefined;
  onCleanup(() => window.clearTimeout(timer));

  const fail = (message: string) => {
    window.clearTimeout(timer);
    setError(message);
    setTicket(null);
    setStarted(false);
  };

  const poll = (email: string, password: string, deadline: number) => {
    timer = window.setTimeout(async () => {
      try {
        const response = await registerDevice(email, password);

        if (response.type === 'Success') {
          navigate('/login/end', { state: { email, password } });
          return;
        }

        if (response.content !== NOT_APPROVED_YET) {
          fail(t(`login.status.device_register.${response.content}`));
          return;
        }

        if (Date.now() >= deadline) {
          fail(t('login.passcode_expired'));
          return;
        }

        poll(email, password, deadline);
      } catch (e) {
        fail(String(e));
      }
    }, POLL_INTERVAL_MS);
  };

  const start = async (permanent: boolean) => {
    const data = input();
    if (!data?.email || !data?.password) {
      setError(t('login.required_id_password'));
      return;
    }

    setError(null);
    setStarted(true);

    try {
      const response = await requestPasscode(data.email, data.password, permanent);

      if (response.type !== 'Success') {
        fail(t(`login.status.passcode.${response.content}`));
        return;
      }

      setTicket(response.content);

      const seconds = Math.min(Math.max(response.content.remainingSeconds, 1), 600);
      poll(data.email, data.password, Date.now() + seconds * 1000);
    } catch (e) {
      fail(String(e));
    }
  };

  return (
    <div class={styles.container}>
      <Show when={!started()}>
        <div class={styles.tool}>
          <Button variant={'text'} onClick={() => start(false)}>
            <Trans key={'login.register_type.temporary'} />
          </Button>
          <Button onClick={() => start(true)}>
            <Trans key={'login.register_type.permanent'} />
          </Button>
        </div>
      </Show>
      <ErrorTip message={error() ?? undefined} />
      <Show when={ticket()}>
        {(current) => (
          <div style={{ 'text-align': 'center', color: '#fff' }}>
            <p><Trans key={'login.passcode_waiting'} /></p>
            <p style={{ 'font-size': '2.5rem', 'letter-spacing': '0.4rem', 'font-weight': 700 }}>
              {current().passcode}
            </p>
            <p><Trans key={'login.passcode_waiting_tip'} /></p>
          </div>
        )}
      </Show>
    </div>
  );
};
