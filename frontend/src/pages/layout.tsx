import { ParentProps } from 'solid-js';
import { Router, Routes, hashIntegration } from '@solidjs/router';
import { Transition } from 'solid-transition-group';

import { I18nProvider } from '@/features/i18n';
import { ConfigProvider } from '@/features/config';
import { classes, themeRoot } from '@/features/theme';

import * as styles from './layout.css';

export const Provider = (props: ParentProps) => (
  <I18nProvider>
    <ConfigProvider>
      {props.children}
    </ConfigProvider>
  </I18nProvider>
);

export const Layout = (props: ParentProps) => {
  return (
    <Provider>
      <Router source={hashIntegration()}>
        <div
          classList={{
            [themeRoot]: true,
            [styles.container]: true,
          }}
        >
          <Transition appear mode={'outin'} {...classes.transition.scale}>
            <Routes>
              {props.children}
            </Routes>
          </Transition>
        </div>
      </Router>
    </Provider>
  );
};
