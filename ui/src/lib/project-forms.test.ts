import { expect, test } from "vitest";
import {
  globError,
  githubEntryMessage,
  parseGlobs,
  suggestedName,
  validateGlobsField,
  validateGithubForm,
  validateProjectForm,
} from "./project-forms";

test("globError — supported patterns pass", () => {
  expect(globError("**/*.ts")).toBeNull();
  expect(globError("tests/**")).toBeNull();
  expect(globError("dist/")).toBeNull();
  expect(globError("ROADMAP.md")).toBeNull();
  expect(globError("a?b.ts")).toBeNull(); // `?` is literal (engine)
  expect(globError("")).toBeNull();
});

test("globError — character classes and braces are rejected", () => {
  expect(globError("[")).toMatch(/character classes/);
  expect(globError("src/[a-z]")).toMatch(/character classes/);
  expect(globError("a]")).toMatch(/character classes/);
  expect(globError("**/{a,b}")).toMatch(/brace alternation/);
});

test("parseGlobs — commas, newlines, spaces and empties", () => {
  expect(parseGlobs("tests/**, **/*.test.ts")).toEqual(["tests/**", "**/*.test.ts"]);
  expect(parseGlobs("tests/**\ndist/\n\n")).toEqual(["tests/**", "dist/"]);
  expect(parseGlobs("  ")).toEqual([]);
  expect(parseGlobs("")).toEqual([]);
  expect(parseGlobs("one")).toEqual(["one"]);
});

test("validateGlobsField — quotes the offending pattern, otherwise null", () => {
  expect(validateGlobsField("tests/**, [")).toBe('invalid glob "[": character classes ([…]) are not supported (only * and **)');
  expect(validateGlobsField("tests/**, dist/**")).toBeNull();
});

test("suggestedName — path basename, trailing slashes ignored", () => {
  expect(suggestedName("/home/x/my-repo")).toBe("my-repo");
  expect(suggestedName("/home/x/my-repo/")).toBe("my-repo");
  expect(suggestedName("my-repo")).toBe("my-repo");
  expect(suggestedName("/")).toBe("");
  expect(suggestedName("  ")).toBe("");
});

test("githubEntryMessage — a URL in the path field points to the source selector", () => {
  expect(githubEntryMessage("https://github.com/x/y")).toMatch(/source selector/);
  expect(githubEntryMessage("http://github.com/x/y")).toMatch(/source selector/);
  expect(githubEntryMessage("git@github.com:x/y")).toMatch(/source selector/);
  expect(githubEntryMessage("ssh://git@github.com/x/y")).toMatch(/source selector/);
  expect(githubEntryMessage("/home/x/my-repo")).toBeNull();
});

test("validateGithubForm — valid owner/repo/ref: no errors", () => {
  expect(validateGithubForm("ada", "katana", "main")).toEqual({});
  expect(validateGithubForm("ada.dev_x", "katana.git-x", "feature/plus+1")).toEqual({});
  expect(validateGithubForm("ada", "katana", "v1.0.0")).toEqual({});
  expect(validateGithubForm("ada", "katana", "")).toEqual({}); // missing ref = default_branch
});

test("validateGithubForm — required fields and bounded charset (server mirror)", () => {
  expect(validateGithubForm("", "katana", "main")).toEqual({
    owner: "An owner is required.",
  });
  expect(validateGithubForm("ada", "", "main")).toEqual({
    repo: "A repo is required.",
  });
  // Path traversal rejected (the name qualifies a mirror path);
  // a leading `..` is already covered by the first-character rule.
  expect(validateGithubForm("a..b", "katana", "main").owner).toContain("..");
  expect(validateGithubForm("ada", "a..b", "main").repo).toContain("..");
  // Hidden/option component: never a leading `.` or `-`.
  expect(validateGithubForm(".ada", "katana", "main").owner).toContain("alphanumeric");
  expect(validateGithubForm("-ada", "katana", "main").owner).toContain("alphanumeric");
  // Charset: spaces and out-of-bounds characters are rejected.
  expect(validateGithubForm("ada lovelace", "katana", "main").owner).toContain("invalid characters");
  expect(validateGithubForm("ada", "kat/ana", "main").repo).toContain("invalid characters");
});

test("validateGithubForm — ref: never a leading option nor a rev-parse separator", () => {
  expect(validateGithubForm("ada", "katana", "-x").ref).toContain("-\"");
  expect(validateGithubForm("ada", "katana", "/x").ref).toContain("/\"");
  expect(validateGithubForm("ada", "katana", "a:b").ref).toContain(":");
  expect(validateGithubForm("ada", "katana", "a@b").ref).toContain("@");
  expect(validateGithubForm("ada", "katana", "a..b").ref).toContain("..");
  // A full sha passes.
  expect(validateGithubForm("ada", "katana", "3e5c8b8c9d0e1f2a3b4c5d6e7f8a9b0c1d2e3f4a")).toEqual({});
});

test("validateProjectForm — path required, globs validated, optional name", () => {
  // Everything empty: only the path is required.
  expect(validateProjectForm("", "", "", "", "")).toEqual({
    path: "A local repository path is required.",
  });
  // Valid path + valid globs: no errors (name = basename default).
  expect(validateProjectForm("/home/x/repo", "", "tests/**", "", "")).toEqual({});
  // GitHub entry in the path field: dedicated message (the selector).
  expect(validateProjectForm("https://github.com/x/y", "", "", "", "")).toEqual({
    path: expect.stringMatching(/source selector/),
  });
  // One bad glob: one error per offending field, the others pass.
  // Note: the comma being the separator, `{a,b}` is already split into
  // `{a` + `b}` before validation — the first offending pattern is quoted.
  const errors = validateProjectForm("/repo", "x", "ok/**", "[", "{a,b}");
  expect(Object.keys(errors).sort()).toEqual(["blacklist", "roadmapGlobs"]);
  expect(errors.blacklist).toContain('"["');
  expect(errors.roadmapGlobs).toContain('"{a"');
});
