import * as styles from './message-input.css';

import IconSend from '@/pages/main/channel/chat/_assets/icons/send.svg';

export type MessageInputProps = {
  placeholder?: string;
  onSubmit?: (message: string) => void;
  /** Called for every picked, pasted or dropped file. */
  onFile?: (file: File) => void;
};
export const MessageInput = (props: MessageInputProps) => {
  let textarea: HTMLTextAreaElement | null = null;

  const onResize = (target: HTMLTextAreaElement) => {
    textarea = target;

    target.style.height = '0';
    target.style.height = (target.scrollHeight) + 'px';
  };

  const onSubmit = (event: Event) => {
    event.preventDefault();

    const value = textarea?.value?.trim();
    if (value) {
      props.onSubmit?.(value);

      textarea!.value = '';
      onResize(textarea!);
    }
  };
  // Detached input: never part of the page, so no browser/CSS can show a stray "Browse" button.
  const picker = document.createElement('input');
  picker.type = 'file';
  picker.multiple = true;
  picker.onchange = () => {
    sendFiles(picker.files);
    picker.value = '';
  };
  const sendFiles = (files?: FileList | null) => {
    for (const file of Array.from(files ?? [])) props.onFile?.(file);
  };
  const onPaste = (event: ClipboardEvent) => {
    if (event.clipboardData?.files.length) {
      event.preventDefault();
      sendFiles(event.clipboardData.files);
    }
  };
  const onDrop = (event: DragEvent) => {
    if (event.dataTransfer?.files.length) {
      event.preventDefault();
      sendFiles(event.dataTransfer.files);
    }
  };
  const onKeyDown = (event: KeyboardEvent) => {
    if (!event.shiftKey && event.key === 'Enter') onSubmit(event);
  };

  return (
    <form
      class={styles.container}
      onSubmit={onSubmit}
      onDragOver={(event) => event.preventDefault()}
      onDrop={onDrop}
    >
      <button
        type="button"
        class={styles.button}
        title="Attach"
        aria-label="attach file"
        data-testid="attach-button"
        onClick={() => picker.click()}
      >
        +
      </button>
      <textarea
        ref={onResize}
        class={styles.input}
        aria-label="message input"
        data-testid="message-input"
        placeholder={props.placeholder}
        onInput={(event) => onResize(event.target)}
        onKeyDown={onKeyDown}
        onPaste={onPaste}
      />
      <button class={styles.button} aria-label="send" data-testid="send-button">
        <IconSend />
      </button>
    </form>
  );
};
