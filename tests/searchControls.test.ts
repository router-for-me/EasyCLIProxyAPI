import { expect, it } from 'bun:test';
import { readFileSync } from 'node:fs';
import ts from 'typescript';

const owners: Record<string, readonly string[]> = {
  'pages/ApiAccessPage.tsx': ['api-access-search', 'model-discovery-search'],
  'pages/AuthFileManagementPage.tsx': ['auth-files-search', 'model-discovery-search'],
  'components/AuthFileModelsDialog.tsx': ['model-discovery-search'],
  'components/ModelSelectionPanel.tsx': ['model-transfer-search'],
  'pages/ConfigPanel.tsx': ['config-settings-search'],
  'pages/PluginsPage.tsx': ['plugin-search'],
  'pages/EcpaPluginsPage.tsx': ['ecpa-plugin-search'],
  'pages/AgentClientList.tsx': ['agent-client-search'],
  'pages/CoreHealthPanel.tsx': ['core-health-search'],
  'pages/ThinkingAliasesPage.tsx': ['thinking-model-search'],
  'components/AgentModelPicker.tsx': ['agent-model-search'],
  'pages/CodexModelCatalogDialog.tsx': ['codex-catalog-search'],
  'pages/DeepSeekHarnessCatalogDialog.tsx': ['codex-catalog-search'],
  'pages/CodexSessionContextEditor.tsx': ['context-search-box'],
  'components/ThemeSelector.tsx': ['theme-selector-search'],
  'components/CommandPalette.tsx': ['command-palette-search'],
  'pages/QuotaPage.tsx': ['quota-search-control'],
  'pages/UsagePricingView.tsx': ['usage-pricing-search', 'usage-price-sync-search'],
  'pages/UsageEventsView.tsx': ['usage-events-search'],
};

it('keeps SearchInput rooted on .search-control and data-size', () => {
  const text = readFileSync(`${import.meta.dir}/../src/components/SearchInput.tsx`, 'utf8');
  expect(text).toContain("'search-control'");
  expect(text).toContain('data-size={size}');
});

it('keeps every inventoried search frame on the shared focus and sizing contract', () => {
  for (const [file, hooks] of Object.entries(owners)) {
    const source = ts.createSourceFile(file, readFileSync(`${import.meta.dir}/../src/${file}`, 'utf8'), ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
    const matches = new Map<string, ts.JsxAttributes[]>();
    const visit = (node: ts.Node) => {
      if (ts.isJsxOpeningElement(node) || ts.isJsxSelfClosingElement(node)) {
        const tag = node.tagName.getText(source);
        if (tag === 'SearchInput') {
          const containerAttr = node.attributes.properties.find(
            property => ts.isJsxAttribute(property) && property.name.getText(source) === 'containerClassName',
          );
          if (containerAttr && ts.isJsxAttribute(containerAttr) && containerAttr.initializer && ts.isStringLiteral(containerAttr.initializer)) {
            const classes = containerAttr.initializer.text.split(/\s+/);
            const sizeAttr = node.attributes.properties.find(
              property => ts.isJsxAttribute(property) && property.name.getText(source) === 'size',
            );
            if (sizeAttr && ts.isJsxAttribute(sizeAttr) && sizeAttr.initializer) {
              expect(ts.isStringLiteral(sizeAttr.initializer) && ['default', 'compact'].includes(sizeAttr.initializer.text)).toBe(true);
            }
            for (const hook of hooks.filter(item => classes.includes(item))) {
              matches.set(hook, [...matches.get(hook) ?? [], node.attributes]);
            }
          }
        } else {
          const attribute = node.attributes.properties.find(property => ts.isJsxAttribute(property) && property.name.getText(source) === 'className');
          if (attribute && ts.isJsxAttribute(attribute) && attribute.initializer && ts.isStringLiteral(attribute.initializer)) {
            const classes = attribute.initializer.text.split(/\s+/);
            for (const hook of hooks.filter(hook => classes.includes(hook))) {
              expect(classes).toContain('search-control');
              const size = node.attributes.properties.find(property => ts.isJsxAttribute(property) && property.name.getText(source) === 'data-size');
              expect(size && ts.isJsxAttribute(size) && size.initializer && ts.isStringLiteral(size.initializer) && ['default', 'compact'].includes(size.initializer.text)).toBe(true);
              matches.set(hook, [...matches.get(hook) ?? [], node.attributes]);
            }
          }
        }
      }
      ts.forEachChild(node, visit);
    };
    visit(source);
    for (const hook of hooks) expect(matches.get(hook)?.length).toBeGreaterThan(0);
  }
});
