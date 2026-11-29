import { describe, expect, it } from 'bun:test';
import { renderToStaticMarkup } from 'react-dom/server';
import { I18nProvider } from '../src/i18n';
import { Badge } from '../src/components/Badge';
import { Button, IconButton } from '../src/components/Button';
import { PageHeader } from '../src/components/PageHeader';
import { SearchInput } from '../src/components/SearchInput';
import { PageLoadingSkeleton, ResourceSkeleton, Skeleton } from '../src/components/Skeleton';

const renderWithI18n = (node: React.ReactNode) =>
  renderToStaticMarkup(<I18nProvider>{node}</I18nProvider>);

describe('shared UI primitives', () => {
  it('maps Button variants, sizes (including compact), loading, and muted link classes', () => {
    const primary = renderToStaticMarkup(<Button variant="primary" size="compact">Save</Button>);
    expect(primary).toContain('class="primary-button compact-button"');
    expect(primary).toContain('type="button"');

    const loading = renderToStaticMarkup(<Button variant="danger" size="sm" loading>Delete</Button>);
    expect(loading).toContain('class="danger-button small-button"');
    expect(loading).toContain('disabled=""');
    expect(loading).toContain('aria-busy="true"');

    const link = renderToStaticMarkup(<Button variant="link" muted>Reset</Button>);
    expect(link).toContain('class="link-button muted"');
  });

  it('maps IconButton aria-label, quiet, variant, and size classes', () => {
    const iconBtn = renderToStaticMarkup(
      <IconButton aria-label="Close dialog" variant="ghost" size="xs">
        <span>x</span>
      </IconButton>,
    );
    expect(iconBtn).toContain('class="icon-button quiet ghost tiny-button"');
    expect(iconBtn).toContain('aria-label="Close dialog"');
  });

  it('renders SearchInput as a div.search-control with data-size and conditional clear button', () => {
    const empty = renderWithI18n(
      <SearchInput
        value=""
        onChange={() => {}}
        containerClassName="api-access-search"
        placeholder="Search providers"
      />,
    );
    expect(empty).toContain('<div class="search-control api-access-search" data-size="default">');
    expect(empty).not.toContain('<button');

    const filled = renderWithI18n(
      <SearchInput
        value="claude"
        onChange={() => {}}
        size="compact"
        containerClassName="plugin-search"
        clearButtonClassName="plugin-search-clear"
        trailing={<kbd>/</kbd>}
      />,
    );
    expect(filled).toContain('<div class="search-control plugin-search" data-size="compact">');
    expect(filled).toContain('plugin-search-clear');
    expect(filled).toContain('<kbd>/</kbd>');
  });

  it('renders Badge tones, sizes, shapes, and status dots', () => {
    const badge = renderToStaticMarkup(
      <Badge tone="accent" size="sm" shape="rect" dot>
        Active
      </Badge>,
    );
    expect(badge).toContain('class="ui-badge ui-badge-accent ui-badge-sm ui-badge-rect"');
    expect(badge).toContain('class="ui-badge-dot"');
    expect(badge).toContain('Active');
  });

  it('renders PageHeader and Skeleton variants with accessible status labels', () => {
    const header = renderToStaticMarkup(
      <PageHeader title="Routing" subtitle="Manage priority" actions={<Button>Refresh</Button>} />,
    );
    expect(header).toContain('class="ui-page-header"');
    expect(header).toContain('Routing');

    const rowsSkeleton = renderToStaticMarkup(<ResourceSkeleton label="Loading items" rows={2} variant="rows" />);
    expect(rowsSkeleton).toContain('class="ui-skeleton-resource ui-skeleton-resource-rows"');
    expect(rowsSkeleton).toContain('aria-busy="true"');
    expect(rowsSkeleton).toContain('Loading items');

    const cardsSkeleton = renderToStaticMarkup(<ResourceSkeleton label="Loading cards" rows={2} variant="cards" />);
    expect(cardsSkeleton).toContain('ui-skeleton-resource-cards');

    const pageSkeleton = renderToStaticMarkup(<PageLoadingSkeleton label="Loading page" />);
    expect(pageSkeleton).toContain('ui-skeleton-page');

    const textSkeleton = renderToStaticMarkup(<Skeleton variant="text" width="50%" />);
    expect(textSkeleton).toContain('ui-skeleton-text');
  });
});
