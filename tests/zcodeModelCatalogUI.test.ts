import { describe, expect, it } from "bun:test";
import { readFileSync } from "node:fs";
import type { ZCodeCatalogEditorModel, ZCodeModelConfig } from "../src/services/zcodeModelCatalog";

const dialogSource = readFileSync(new URL("../src/pages/ZCodeModelCatalogDialog.tsx", import.meta.url), "utf8");
const configurationSource = readFileSync(new URL("../src-tauri/crates/ecpa-agents/src/configuration.rs", import.meta.url), "utf8");
const catalogSource = readFileSync(new URL("../src-tauri/crates/ecpa-agents/src/zcode.rs", import.meta.url), "utf8");
const usageSource = readFileSync(new URL("../src-tauri/crates/ecpa-usage/src/usage.rs", import.meta.url), "utf8");

function createEditor() {
  const defaults: ZCodeModelConfig = {
    contextWindow: 200_000,
    maxOutputTokens: 32_000,
    supportsImage: true,
    supportsPdf: false,
    supportsVideo: false,
    supportsJsonSchemaOutput: true,
    supportsNativeWebSearch: true,
    supportsMidConversationSystem: true,
    reasoningLevels: ["high"],
    isManual: false,
  };
  let models: ZCodeCatalogEditorModel[] = ["selected", "other"].map((id) => ({
    id,
    enabled: true,
    configuration: { ...defaults },
    defaults,
  }));
  const callbacks = dialogSource.slice(
    dialogSource.indexOf("  const updateSelectedConfig ="),
    dialogSource.indexOf("  const restoreSelectedDefaults =")
  );
  const transpiler = new Bun.Transpiler({ loader: "tsx" });
  const createCallbacks = new Function("setModels", "selectedId", "selectedModel", transpiler.transformSync(`
    ${callbacks}
    return { updateSelectedConfig, toggleReasoningLevel };
  `));
  const editor = createCallbacks(
    (updater: (previous: ZCodeCatalogEditorModel[]) => ZCodeCatalogEditorModel[]) => {
      models = updater(models);
    },
    "selected",
    models[0]
  ) as {
    updateSelectedConfig: (updater: (previous: ZCodeModelConfig) => ZCodeModelConfig) => void;
    toggleReasoningLevel: (level: string) => void;
  };
  const activeLevels = dialogSource.match(/const activeLevels = ([\s\S]*?);/)?.[1];
  expect(activeLevels).toBeDefined();
  const getActiveLevels = new Function("selectedModel", `return ${activeLevels};`);
  return {
    ...editor,
    models: () => models,
    activeLevels: (): string[] => getActiveLevels(models[0]),
  };
}

describe("ZCode model catalog editing", () => {
  it.each([
    ["contextWindow", 123_456],
    ["maxOutputTokens", 12_345],
    ["reasoningLevels", []],
    ["supportsImage", false],
    ["supportsPdf", true],
    ["supportsVideo", true],
    ["supportsJsonSchemaOutput", false],
    ["supportsNativeWebSearch", false],
    ["supportsMidConversationSystem", false],
    ["reasoningMap", "{}"],
  ] as const)("marks edits to %s as manual", (field, value) => {
    const editor = createEditor();
    const other = editor.models()[1];
    editor.updateSelectedConfig((previous) => ({ ...previous, [field]: value }));
    expect(editor.models()[0].configuration[field]).toEqual(value);
    expect(editor.models()[0].configuration.isManual).toBe(true);
    expect(editor.models()[1]).toBe(other);
    expect(editor.models()[0].defaults.isManual).toBe(false);
  });

  it("keeps the final chip deselected and toggles from an empty selection", () => {
    const editor = createEditor();
    editor.toggleReasoningLevel("high");
    expect(editor.models()[0].configuration.reasoningLevels).toEqual([]);
    expect(editor.activeLevels()).toEqual([]);
    expect(editor.models()[0].configuration.isManual).toBe(true);
    editor.toggleReasoningLevel("low");
    expect(editor.activeLevels()).toEqual(["low"]);
    editor.toggleReasoningLevel("low");
    editor.toggleReasoningLevel("high");
    expect(editor.activeLevels()).toEqual(["high"]);
  });

  it("normalizes empty reasoning lists before writing a manual rule", () => {
    const builder = catalogSource.slice(catalogSource.indexOf("fn build_zcode_rule_object("), catalogSource.indexOf("fn extract_managed_rules("));
    expect(builder).toContain("sanitize_reasoning_levels(&config.reasoning_levels)");
    expect(builder).toMatch(/if levels\.is_empty\(\) && config\.is_manual \{\s*levels = ZCODE_MANUAL_REASONING_LEVELS_FALLBACK/);
    expect(builder).toContain('specs.remove("reasoningLevel")');
    expect(builder).toContain('rl.insert("values".into(), json!(levels))');
  });

  it("prioritizes saved context windows over inferred defaults on apply and reload", () => {
    expect(configurationSource).toMatch(/Some\(500_000\) \| None => manual\.and_then\([^\n]+\/config\/properties\/contextWindow[^\n]+\s*\.or\(inferred_cw\)\.or\(option.context_window\)/);
    expect(catalogSource).toContain('p.get("contextWindow")).and_then(Value::as_u64).or_else(|| fallback.and_then(|d| d.context_window))');
  });

  it("keeps catalog reasoning choices independent of usage failures", () => {
    expect(usageSource).not.toContain("is_effort_failure");
    expect(catalogSource).not.toContain("usage_events");
    expect(configurationSource).not.toContain("usage_events");
    expect(catalogSource).toContain("reasoning_levels: if inferred_rl.is_empty() { option.reasoning_levels.clone() } else { inferred_rl }");
  });
});
