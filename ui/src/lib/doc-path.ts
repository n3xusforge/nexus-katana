export function isSubPath(root: string, absPath: string): boolean {
  if (absPath === root) return true;
  if (!absPath.startsWith(root)) return false;
  const next = absPath.charAt(root.length);
  return next === "/" || next === "\\";
}

export function resolveRelPath(
  currentPath: string,
  href: string,
): string | null {
  let target = href.trim();

  if (target === "") return null;
  if (/^[a-z][a-z0-9+.-]*:/i.test(target)) return null;
  if (target.startsWith("//")) return null;
  if (target.startsWith("#")) return null;

  const hashIdx = target.indexOf("#");
  if (hashIdx >= 0) target = target.slice(0, hashIdx);
  const queryIdx = target.indexOf("?");
  if (queryIdx >= 0) target = target.slice(0, queryIdx);
  if (target === "") return null;

  const dirSegments = (currentPath || ".").split("/").filter((s) =>
    s.length > 0 && s !== "."
  );
  dirSegments.pop();

  const segments = [...dirSegments];
  for (const raw of target.split("/")) {
    const seg = raw.trim();
    if (seg === "" || seg === ".") continue;
    if (seg === "..") {
      if (segments.length === 0) return null;
      segments.pop();
      continue;
    }
    if (seg === ".git" || seg === "node_modules") return null;
    segments.push(seg);
  }

  if (segments.length === 0) return null;
  return segments.join("/");
}

export function resolveDocPath(
  currentPath: string,
  href: string,
): string | null {
  const p = resolveRelPath(currentPath, href);
  if (!p) return null;
  return p.toLowerCase().endsWith(".md") ? p : null;
}
