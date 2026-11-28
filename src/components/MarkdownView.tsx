import Markdown from 'react-markdown';

export function safeMarkdownUrl(value: string): string {
  try {
    const url = new URL(value);
    return ['http:', 'https:', 'mailto:'].includes(url.protocol) ? url.href : '';
  } catch {
    return '';
  }
}

export type MarkdownViewProps = {
  content: string;
  className?: string;
  lang?: string;
  allowImages?: boolean;
  onOpenUrl?: (url: string) => void | Promise<void>;
};

export function MarkdownView({
  content,
  className,
  lang,
  allowImages = false,
  onOpenUrl,
}: MarkdownViewProps) {
  return (
    <div className={className} lang={lang}>
      <Markdown
        skipHtml
        disallowedElements={allowImages ? undefined : ['img']}
        urlTransform={safeMarkdownUrl}
        components={{
          a: ({ href, children }) => {
            if (!href) return <span>{children}</span>;
            if (onOpenUrl) {
              return (
                <a
                  href={href}
                  onClick={(event) => {
                    event.preventDefault();
                    void onOpenUrl(href);
                  }}
                >
                  {children}
                </a>
              );
            }
            return (
              <a href={href} target="_blank" rel="noopener noreferrer">
                {children}
              </a>
            );
          },
        }}
      >
        {content}
      </Markdown>
    </div>
  );
}
