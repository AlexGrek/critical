export interface PrincipalInfo {
  type: "user" | "group" | "service_account" | "pipeline_account";
  name: string;
  avatar_ulid?: string;
  error?: string;
}

export type PrincipalMap = Record<string, PrincipalInfo>;

const AVATAR_DIRS: Record<string, string> = {
  user: "user_avatars",
  users: "user_avatars",
  group: "group_avatars",
  groups: "group_avatars",
  service_account: "service_account_avatars",
  service_accounts: "service_account_avatars",
  pipeline_account: "pipeline_account_avatars",
  pipeline_accounts: "pipeline_account_avatars",
};

const WALLPAPER_DIRS: Record<string, string> = {
  user: "user_wallpapers",
  users: "user_wallpapers",
  group: "group_wallpapers",
  groups: "group_wallpapers",
  service_account: "service_account_wallpapers",
  service_accounts: "service_account_wallpapers",
  pipeline_account: "pipeline_account_wallpapers",
  pipeline_accounts: "pipeline_account_wallpapers",
};

/** Server-side: call from a loader, forwarding the request Cookie header. */
export async function resolvePrincipals(
  ids: string[],
  cookieHeader: string = ""
): Promise<PrincipalMap> {
  const unique = [...new Set(ids)].filter(Boolean);
  if (unique.length === 0) return {};
  try {
    const res = await fetch("http://localhost:3742/api/v1/principals/resolve", {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Cookie: cookieHeader,
      },
      body: JSON.stringify({ ids: unique }),
    });
    if (!res.ok) return {};
    return res.json();
  } catch {
    return {};
  }
}

/** Client-side: uses credentials cookie automatically. */
export async function resolvePrincipalsClient(
  ids: string[]
): Promise<PrincipalMap> {
  const unique = [...new Set(ids)].filter(Boolean);
  if (unique.length === 0) return {};
  try {
    const res = await fetch("/api/v1/principals/resolve", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      credentials: "include",
      body: JSON.stringify({ ids: unique }),
    });
    if (!res.ok) return {};
    return res.json();
  } catch {
    return {};
  }
}

/** Returns the WebP avatar URL, or null if no avatar is available. */
export function principalAvatarUrl(
  type: string,
  avatarUlid: string | undefined | null,
  variant: "thumb" | "hd" = "thumb"
): string | null {
  if (!avatarUlid) return null;
  const dir = AVATAR_DIRS[type];
  if (!dir) return null;
  return `/api/v1/static/${dir}/${avatarUlid}_${variant}.webp`;
}

/** Returns the WebP wallpaper URL, or null if no wallpaper is available. */
export function principalWallpaperUrl(
  type: string,
  wallpaperUlid: string | undefined | null,
  variant: "thumb" | "hd" = "hd"
): string | null {
  if (!wallpaperUlid) return null;
  const dir = WALLPAPER_DIRS[type];
  if (!dir) return null;
  return `/api/v1/static/${dir}/${wallpaperUlid}_${variant}.webp`;
}

/** Upload an avatar or wallpaper for a principal (users, groups, service_accounts, pipeline_accounts). */
export async function uploadPrincipalMedia(
  kind: "users" | "groups" | "service_accounts" | "pipeline_accounts",
  id: string,
  uploadType: "avatar" | "wallpaper",
  file: File
): Promise<{ ulid: string }> {
  const fd = new FormData();
  fd.append("file", file);

  const res = await fetch(
    `/api/v1/global/${kind}/${encodeURIComponent(id)}/upload/${uploadType}`,
    {
      method: "POST",
      credentials: "include",
      body: fd,
    }
  );

  if (!res.ok) {
    let msg = `Upload failed (${res.status})`;
    try {
      const j = (await res.json()) as Record<string, unknown>;
      if (typeof j.error === "string") {
        msg = j.error;
      } else if (j.error && typeof j.error === "object") {
        const nested = (j.error as Record<string, unknown>).message;
        if (typeof nested === "string") msg = nested;
      } else if (typeof j.message === "string") {
        msg = j.message;
      }
    } catch {
      /* ignore non-JSON error body */
    }
    throw new Error(msg);
  }

  return (await res.json()) as { ulid: string };
}

/** Returns up to 2-character initials for a display name. */
export function principalInitials(name: string): string {
  const parts = name.trim().split(/\s+/);
  if (parts.length >= 2) return (parts[0][0] + parts[1][0]).toUpperCase();
  return name.slice(0, 2).toUpperCase();
}
