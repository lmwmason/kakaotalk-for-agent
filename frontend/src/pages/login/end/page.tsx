import { Trans, useTransContext } from '@jellybrick/solid-i18next';
import { createSignal } from 'solid-js';

import { Button } from '@/ui-common/button';

import * as styles from './page.css';
import { useLocation, useNavigate } from '@solidjs/router';
import { loginWithResult } from '@/api';
import { ErrorTip } from '../_components/error-tip';

export const LoginEndPage = () => {
  const [t] = useTransContext();
  const navigate = useNavigate();
  const [error, setError] = createSignal<string | null>(null);
  const location = useLocation<{ email?: string; password?: string; }>();
  const input = () => location.state;

  const onStart = async () => {
    const result = await loginWithResult({
      email: input()?.email ?? '',
      password: input()?.password ?? '',
      saveEmail: true,
      autoLogin: false,
    });

    if (result.type === 'Success') {
      navigate('/main');
    } else if (result.type === 'Error') {
      setError(t(result.key, { detail: result.detail }));
    } else {
      setError(t('login.unknown_error'));
    }
  };

  return (
    <div class={styles.container}>
      <h1 class={styles.title}>
        <Trans key={'login.end_caption_title'} />
      </h1>
      <span class={styles.subtitle}>
        <Trans key={'login.end_caption_subtitle'} />
      </span>
      <ErrorTip message={error()} />
      <Button onClick={onStart}>
        <Trans key={'login.start'} />
      </Button>
    </div>
  );
};
