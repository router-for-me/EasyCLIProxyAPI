import { describe, expect, it } from 'bun:test';
import { getVisualConfigValidationErrors, parseVisualValuesFromYaml } from '../src/pages/configManagement/useVisualConfig';

describe('usage queue retention editor', () => {
  const yaml = (seconds: number) => `observability:\n  usage:\n    redis-usage-queue-retention-seconds: ${seconds}\n`;
  it('loads a stored zero as the effective default and rejects a newly entered zero', () => {
    const values = parseVisualValuesFromYaml(yaml(0));
    expect(values.redisUsageQueueRetentionSeconds).toBe('60');
    expect(getVisualConfigValidationErrors(values).redisUsageQueueRetentionSeconds).toBeUndefined();
    const quoted = parseVisualValuesFromYaml(yaml(0).replace(': 0', ': "0"'));
    expect(getVisualConfigValidationErrors(quoted).redisUsageQueueRetentionSeconds).toBe('integer_range_1_3600');
    values.redisUsageQueueRetentionSeconds = '0';
    expect(getVisualConfigValidationErrors(values).redisUsageQueueRetentionSeconds).toBe('integer_range_1_3600');
  });
  it('requires a value when editing a managed local field but allows deleting a remote override', () => {
    const values = parseVisualValuesFromYaml(yaml(600));
    expect(values.redisUsageQueueRetentionSeconds).toBe('600');
    values.redisUsageQueueRetentionSeconds = '';
    expect(getVisualConfigValidationErrors(values, undefined, true).redisUsageQueueRetentionSeconds).toBe('integer_range_1_3600');
    expect(getVisualConfigValidationErrors(values, undefined, false).redisUsageQueueRetentionSeconds).toBeUndefined();
  });
});
