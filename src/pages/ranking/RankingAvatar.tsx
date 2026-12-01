import { useEffect, useState } from 'react';
import { loadRankingAvatarDataUrl } from '../../services/ranking';

export interface RankingAvatarProps {
  avatarUrl?: string | null;
  avatarId?: string | null;
  name?: string;
  size?: number;
}

export function RankingAvatar({
  avatarUrl,
  avatarId,
  name,
  size = 28,
}: RankingAvatarProps) {
  const cleanGithub = avatarUrl?.trim() || '';
  const cleanId = avatarId?.trim() || '';
  const [src, setSrc] = useState<string | null>(null);
  const [imgFailed, setImgFailed] = useState(false);

  useEffect(() => {
    let cancelled = false;
    setImgFailed(false);

    async function load() {
      if (cleanGithub) {
        const gh = await loadRankingAvatarDataUrl({ githubAvatarUrl: cleanGithub });
        if (cancelled) return;
        if (gh) {
          setSrc(gh);
          return;
        }
      }
      if (cleanId) {
        const cat = await loadRankingAvatarDataUrl({ avatarId: cleanId });
        if (cancelled) return;
        if (cat) {
          setSrc(cat);
          return;
        }
      }
      if (!cancelled) setSrc(null);
    }

    void load();
    return () => {
      cancelled = true;
    };
  }, [cleanGithub, cleanId]);

  const fallback = (name?.trim().slice(0, 1) || '#').toUpperCase();
  let hash = 0;
  const seed = name?.trim() || cleanId || cleanGithub || 'x';
  for (let i = 0; i < seed.length; i += 1) {
    hash = ((hash * 31) + seed.charCodeAt(i)) | 0;
  }
  const paletteIndex = Math.abs(hash) % 6;

  return (
    <span
      className="ranking-avatar"
      data-palette={src && !imgFailed ? undefined : String(paletteIndex)}
      style={{ width: size, height: size, fontSize: Math.max(11, Math.round(size * 0.4)) }}
      aria-hidden="true"
    >
      {src && !imgFailed ? (
        <img
          key={src}
          src={src}
          alt=""
          width={size}
          height={size}
          loading="lazy"
          decoding="async"
          className="ranking-avatar-img"
          onError={() => setImgFailed(true)}
        />
      ) : (
        fallback
      )}
    </span>
  );
}
