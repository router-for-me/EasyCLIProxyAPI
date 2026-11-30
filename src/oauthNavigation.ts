export const oauthSubpages = [
  { id: 'login', labelKey: 'oauth.title' },
  { id: 'acp', labelKey: 'oauth.acp.tab' },
] as const;

export type OAuthSubpage = (typeof oauthSubpages)[number]['id'];
