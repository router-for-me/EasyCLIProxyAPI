import { formatCachedNumber } from './intlCache';

const THOUSAND = 1_000;
const MILLION = 1_000_000;
const BILLION = 1_000_000_000;
const INT_FMT: Intl.NumberFormatOptions = { maximumFractionDigits: 0 };
const ONE_DEC_FMT: Intl.NumberFormatOptions = { maximumFractionDigits: 1 };
const SEC_SHORT_FMT: Intl.NumberFormatOptions = { maximumFractionDigits: 2, minimumFractionDigits: 1 };
const SEC_LONG_FMT: Intl.NumberFormatOptions = { maximumFractionDigits: 1, minimumFractionDigits: 0 };

export const formatUsageNumber = (value: number, locale: string) => {
  const amount = Number.isFinite(value) ? value : 0;
  const absolute = Math.abs(amount);
  const useBillions = absolute >= BILLION || Math.round((absolute / MILLION) * 10) / 10 >= 1_000;
  const useMillions = !useBillions && (absolute >= MILLION || Math.round((absolute / THOUSAND) * 10) / 10 >= 1_000);
  const useThousands = !useBillions && !useMillions && absolute >= THOUSAND;
  const divisor = useBillions ? BILLION : useMillions ? MILLION : useThousands ? THOUSAND : 1;
  const unit = useBillions ? 'B' : useMillions ? 'M' : useThousands ? 'K' : '';
  return `${formatCachedNumber(locale, amount / divisor, divisor === 1 ? INT_FMT : ONE_DEC_FMT)}${unit}`;
};

export const formatDuration = (value: number, locale: string) => {
  const milliseconds = Number.isFinite(value) ? Math.max(0, value) : 0;
  if (milliseconds < 1_000) return `${formatCachedNumber(locale, milliseconds, INT_FMT)} ms`;
  const seconds = milliseconds / 1_000;
  return `${formatCachedNumber(locale, seconds, seconds >= 10 ? SEC_LONG_FMT : SEC_SHORT_FMT)} s`;
};
