'use strict';

function usageTracker(onUsage) {
  const latest = {};
  return usage => {
    if (!usage) return;
    const fields = {
      promptTokenCount: usage.input_tokens ?? usage.prompt_tokens,
      outputTokenCount: usage.output_tokens ?? usage.completion_tokens,
      totalTokenCount: usage.total_tokens,
      cachedContentTokenCount: usage.input_tokens_details?.cached_tokens ??
        usage.prompt_tokens_details?.cached_tokens ?? usage.prompt_cache_hit_tokens,
      thoughtsTokenCount: usage.output_tokens_details?.reasoning_tokens ?? usage.completion_tokens_details?.reasoning_tokens,
      cacheWriteTokens: usage.input_tokens_details?.cache_write_tokens ?? usage.cache_creation_input_tokens,
    };
    let reported = false;
    for (const [key, value] of Object.entries(fields)) {
      if (!Number.isSafeInteger(value) || value < 0) continue;
      latest[key] = value;
      reported = true;
    }
    if (!reported) return;
    const { cacheWriteTokens, ...counts } = latest;
    onUsage?.(counts, cacheWriteTokens);
    const { outputTokenCount, ...gemini } = counts;
    if (outputTokenCount !== undefined) {
      gemini.candidatesTokenCount = Math.max(0, outputTokenCount - (gemini.thoughtsTokenCount ?? 0));
    }
    return { metadata: gemini, cacheWriteTokens, counts };
  };
}

function cacheSample(usage) {
  if (usage?.promptTokenCount === undefined || usage.cachedContentTokenCount === undefined) return;
  return { promptTokens: usage.promptTokenCount, cachedTokens: usage.cachedContentTokenCount };
}

module.exports = { usageTracker, cacheSample };
