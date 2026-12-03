function copyTextWithExecCommand(text: string): void {
  if (
    typeof document === 'undefined'
    || !document.body
    || typeof document.execCommand !== 'function'
  ) {
    throw new Error('Clipboard API is unavailable');
  }
  const previousFocus =
    typeof HTMLElement !== 'undefined' && document.activeElement instanceof HTMLElement
      ? document.activeElement
      : null;
  const dialogHost =
    previousFocus && typeof previousFocus.closest === 'function'
      ? previousFocus.closest('dialog[open]')
      : null;
  const container = dialogHost ?? document.body;
  const textarea = document.createElement('textarea');
  textarea.value = text;
  textarea.setAttribute('readonly', '');
  textarea.setAttribute('aria-hidden', 'true');
  textarea.style.position = 'fixed';
  textarea.style.top = '0';
  textarea.style.left = '0';
  textarea.style.width = '1px';
  textarea.style.height = '1px';
  textarea.style.padding = '0';
  textarea.style.border = '0';
  textarea.style.opacity = '0';
  textarea.style.pointerEvents = 'none';
  container.appendChild(textarea);
  try {
    textarea.focus({ preventScroll: true });
    textarea.select();
    if (typeof textarea.setSelectionRange === 'function') {
      textarea.setSelectionRange(0, text.length);
    }
    const copied = document.execCommand('copy');
    if (!copied) {
      throw new Error('Copy command returned false');
    }
  } finally {
    container.removeChild(textarea);
    if (previousFocus && previousFocus.isConnected) {
      previousFocus.focus({ preventScroll: true });
    }
  }
}

/**
 * Copies plain text to the clipboard using the async Clipboard API in secure
 * contexts, falling back to a hidden `<textarea>` + `document.execCommand('copy')`
 * on non-HTTPS LAN WebUI origins or restricted webviews.
 */
export async function copyTextToClipboard(text: string): Promise<void> {
  const canUseAsyncClipboard =
    typeof navigator !== 'undefined'
    && typeof navigator.clipboard?.writeText === 'function'
    && (typeof window === 'undefined' || window.isSecureContext !== false);
  if (canUseAsyncClipboard) {
    try {
      await navigator.clipboard.writeText(text);
      return;
    } catch {
      // Fall back to textarea selection copy when Clipboard API is rejected.
    }
  }
  copyTextWithExecCommand(text);
}
