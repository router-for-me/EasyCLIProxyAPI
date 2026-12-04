import { describe, expect, test } from 'bun:test';
import {
  cloneCodexModelConfiguration,
  codexContextSourceHint,
  codexMultiAgentVersionOptions,
  sameCodexModelConfiguration,
  setCodexModelsVisibility,
  toggleCodexReasoningLevel,
  validateCodexModelConfiguration,
  type CodexModelConfiguration,
  type CodexCatalogEditorModel,
} from '../src/services/codexModelCatalog';

const configuration = (): CodexModelConfiguration => ({
  display_name: 'Third Party',
  description: null,
  base_instructions: 'You are a helpful coding assistant.',
  context_window: 128_000,
  max_context_window: 128_000,
  effective_context_window_percent: 95,
  auto_compact_token_limit: null,
  default_reasoning_level: 'medium',
  supported_reasoning_levels: [
    { effort: 'low', description: 'Low' },
    { effort: 'medium', description: 'Medium' },
    { effort: 'high', description: 'High' },
  ],
  input_modalities: ['text', 'image'],
  visibility: 'list',
  supports_parallel_tool_calls: false,
  supports_search_tool: false,
  multi_agent_version: null,
});

describe('Codex 模型列表编辑', () => {
  test('仅修改 Tool Search 也能触发保存，并可恢复默认值', () => {
    const original = configuration();
    const edited = cloneCodexModelConfiguration(original);
    edited.supports_search_tool = true;
    expect(sameCodexModelConfiguration(original, edited)).toBeFalse();
    expect(validateCodexModelConfiguration(edited)).toBeNull();
    expect(original.supports_search_tool).toBeFalse();
    expect(sameCodexModelConfiguration(original, cloneCodexModelConfiguration(original))).toBeTrue();
  });
  test('仅修改多代理版本也能触发保存，并可恢复默认值', () => {
    const original = configuration();
    const edited = cloneCodexModelConfiguration(original);
    edited.multi_agent_version = 'v2';
    expect(sameCodexModelConfiguration(original, edited)).toBeFalse();
    expect(validateCodexModelConfiguration(edited)).toBeNull();
    expect(original.multi_agent_version).toBeNull();
    edited.multi_agent_version = original.multi_agent_version;
    expect(sameCodexModelConfiguration(original, edited)).toBeTrue();
  });
  test('多代理版本选项保留继承值和已保存值且不重复', () => {
    expect(codexMultiAgentVersionOptions(null, undefined)).toEqual(['v2', 'v3', 'v1', 'disabled']);
    expect(codexMultiAgentVersionOptions('v2', 'v8', 'v9', 'v9')).toEqual(['v2', 'v3', 'v1', 'disabled', 'v8', 'v9']);
  });
  test('识别系统提示词修改并拒绝空提示词', () => {
    const original = configuration();
    const edited = { ...original, base_instructions: '请用中文回答。\n保留换行。' };
    expect(sameCodexModelConfiguration(original, edited)).toBeFalse();
    expect(validateCodexModelConfiguration(edited)).toBeNull();
    expect(validateCodexModelConfiguration({ ...original, base_instructions: ' \n ' }))
      .toBe('agents.catalog.invalidPrompt');
  });
  test("区分 Codex 客户端 API、模板后备与自定义上下文", () => {
    const model: CodexCatalogEditorModel = {
      slug: "model-a", hasOfficialTemplate: true, customized: false,
      contextSource: "client", configuration: configuration(), defaults: configuration(),
    };
    expect(codexContextSourceHint(model)).toBe("agents.catalog.contextSource.client");
    expect(codexContextSourceHint({ ...model, contextSource: "template" }))
      .toBe("agents.catalog.contextSource.template");
    model.configuration.context_window = 64_000;
    expect(codexContextSourceHint(model)).toBe("agents.catalog.contextSource.customized");
    model.configuration = cloneCodexModelConfiguration(model.defaults);
    expect(codexContextSourceHint(model)).toBe("agents.catalog.contextSource.client");
  });

  test('克隆配置时隔离数组字段', () => {
    const original = configuration();
    const cloned = cloneCodexModelConfiguration(original);
    cloned.supported_reasoning_levels[0].description = 'Changed';
    cloned.input_modalities.pop();

    expect(original.supported_reasoning_levels[0].description).toBe('Low');
    expect(original.input_modalities).toEqual(['text', 'image']);
    expect(sameCodexModelConfiguration(original, cloned)).toBeFalse();
  });

  test('移除默认思考等级时选择剩余可用等级', () => {
    const updated = toggleCodexReasoningLevel(configuration(), 'medium', false, []);
    expect(updated.supported_reasoning_levels.map((level) => level.effort)).toEqual(['low', 'high']);
    expect(updated.default_reasoning_level).toBe('low');
  });

  test('校验上下文、压缩阈值和输入类型', () => {
    expect(validateCodexModelConfiguration(configuration())).toBeNull();
    expect(validateCodexModelConfiguration({ ...configuration(), max_context_window: 64_000 }))
      .toBe('agents.catalog.invalidMaximum');
    expect(validateCodexModelConfiguration({ ...configuration(), auto_compact_token_limit: 200_000 }))
      .toBe('agents.catalog.invalidCompact');
    expect(validateCodexModelConfiguration({ ...configuration(), input_modalities: [] }))
      .toBe('agents.catalog.invalidModalities');
  });

  test('supports batch and single-model visibility updates for targeted slugs only', () => {
    const models: CodexCatalogEditorModel[] = [
      {
        slug: 'gpt-5.2-codex',
        hasOfficialTemplate: true,
        customized: false,
        contextSource: 'client',
        configuration: configuration(),
        defaults: configuration(),
      },
      {
        slug: 'gpt-5.1-codex-mini',
        hasOfficialTemplate: true,
        customized: false,
        contextSource: 'client',
        configuration: configuration(),
        defaults: configuration(),
      },
    ];
    const hiddenMini = setCodexModelsVisibility(models, ['gpt-5.1-codex-mini'], 'hide');
    expect(hiddenMini[0].configuration.visibility).toBe('list');
    expect(hiddenMini[1].configuration.visibility).toBe('hide');

    const allHidden = setCodexModelsVisibility(hiddenMini, ['gpt-5.2-codex', 'gpt-5.1-codex-mini'], 'hide');
    expect(allHidden.map((model) => model.configuration.visibility)).toEqual(['hide', 'hide']);

    const allShown = setCodexModelsVisibility(allHidden, ['gpt-5.2-codex', 'gpt-5.1-codex-mini'], 'list');
    expect(allShown.map((model) => model.configuration.visibility)).toEqual(['list', 'list']);
  });
});
