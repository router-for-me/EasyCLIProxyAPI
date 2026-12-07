declare module 'virtual:i18n-locale/*' {
  import type { MessageKey } from './resources';
  const messages: Partial<Record<MessageKey, string>>;
  export default messages;
}
