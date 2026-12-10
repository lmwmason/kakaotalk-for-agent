import { For, createSignal } from 'solid-js';

import * as styles from './image-message.css';

export type ImageMessageProps = {
  urls?: string[];
}
export const ImageMessage = (props: ImageMessageProps) => {
  const [failed, setFailed] = createSignal(0);

  return (
    <div data-grid-type={(props.urls?.length ?? 0) % 3} class={styles.container}>
      <For each={props.urls}>
        {(url) => (
          <img
            src={url}
            class={styles.image}
            alt=""
            onError={() => setFailed((n) => n + 1)}
          />
        )}
      </For>
      {failed() > 0 && <span>이미지를 불러올 수 없습니다 ({failed()})</span>}
    </div>
  );
};
