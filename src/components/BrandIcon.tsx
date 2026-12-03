import { Boxes } from 'lucide-react';
import openai from '../assets/icons/openai-light.svg';
import codex from '../assets/icons/codex.svg';
import claude from '../assets/icons/claude.svg';
import gemini from '../assets/icons/gemini.svg';
import deepseek from '../assets/icons/deepseek.svg';
import kimi from '../assets/icons/kimi-light.svg';
import antigravity from '../assets/icons/antigravity.svg';
import copilot from '../assets/icons/copilot.svg';
import zcode from '../assets/icons/zcode.png';
import stepcode from '../assets/icons/stepcode.png';
import opencode from '../assets/icons/opencode.svg';
import pi from '../assets/icons/pi-logo-on-light.svg';
import vertex from '../assets/icons/vertex.svg';
import devin from '../assets/icons/devin.svg';
import meta from '../assets/icons/meta.svg';
import workbuddy from '../assets/icons/workbuddy.png';
import grok from '../assets/icons/grok.svg';
import openclaw from '../assets/icons/openclaw.svg';
import hermes from '../assets/icons/hermes.png';
import zai from '../assets/icons/zai.svg';

const brands: [RegExp, string, boolean][] = [
  [/codex|mcode/i, codex, false], [/claude|anthropic/i, claude, false], [/gemini/i, gemini, false],
  [/deepseek|\bdsh\b/i, deepseek, false], [/kimi/i, kimi, true], [/antigravity/i, antigravity, false],
  [/copilot/i, copilot, true], [/workbuddy|codebuddy/i, workbuddy, false], [/grok|xai/i, grok, true],
  [/zcode/i, zcode, false], [/opencode/i, opencode, false], [/openclaw/i, openclaw, false],
  [/hermes/i, hermes, false], [/\bz\.?ai\b|glm|zhipu/i, zai, false],
  [/\b(pi|omp)\b/i, pi, true], [/vertex/i, vertex, false], [/devin/i, devin, true],
  [/meta|llama/i, meta, false], [/openai|gpt|\bo[134]\b/i, openai, true],
];

export function BrandIcon({ name, size = 18 }: { name: string; size?: number }) {
  if (name.toLowerCase() === 'stepcode') return <img src={stepcode} width={size} height={size} alt="" aria-hidden="true" />;
  const match = brands.find(([pattern]) => pattern.test(name));
  return match
    ? <img src={match[1]} width={size} height={size} alt="" aria-hidden="true" data-monochrome={match[2] ? 'true' : undefined} />
    : <Boxes size={size} aria-hidden="true" />;
}
