// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from "vitest";
import { render } from "preact";
import {
  LANGUAGES,
  LanguageProvider,
  detectLanguage,
  persistedLang,
  setLanguage,
  t,
  useT,
  lang,
} from "./index";
import { en } from "./catalogues/en";
import { fr } from "./catalogues/fr";
import { de } from "./catalogues/de";
import { es as esCatalogue } from "./catalogues/es";
import { it as itCatalogue } from "./catalogues/it";

/**
 * i18n tests (SPEC-045): pure `navigator.language` → language mapping;
 * `t()` key × language → text (`{name}` interpolation); runtime EN
 * fallback on a partial catalogue (contract 1); completeness: every
 * language carries EXACTLY the EN keys (typing guarantees it at compile
 * time, this test locks it at runtime); provider: language change is
 * IMMEDIATE (re-render without reload, no URL movement) and
 * `<html lang>` kept up to date; `dr.lang` persistence (`persistedSignal`
 * pattern).
 */

describe("detectLanguage — navigator.language → language mapping", () => {
  it("maps subregional prefixes onto the supported languages", () => {
    expect(detectLanguage("fr-FR")).toBe("fr");
    expect(detectLanguage("fr")).toBe("fr");
    expect(detectLanguage("de-AT")).toBe("de");
    expect(detectLanguage("es-MX")).toBe("es");
    expect(detectLanguage("it-CH")).toBe("it");
    expect(detectLanguage("en-US")).toBe("en");
    expect(detectLanguage("en")).toBe("en");
  });

  it("falls back to EN for an unsupported or missing language", () => {
    expect(detectLanguage("pt-BR")).toBe("en");
    expect(detectLanguage("ja-JP")).toBe("en");
    expect(detectLanguage("")).toBe("en");
    expect(detectLanguage(null)).toBe("en");
    expect(detectLanguage(undefined)).toBe("en");
  });

  it("ignores the language code case", () => {
    expect(detectLanguage("FR-fr")).toBe("fr");
    expect(detectLanguage("DE")).toBe("de");
  });
});

describe("persistedLang — validation of the persisted value", () => {
  it("accepts only a supported code", () => {
    for (const language of LANGUAGES) {
      expect(persistedLang(language.code)).toBe(language.code);
    }
    expect(() => persistedLang("xx")).toThrow();
    expect(() => persistedLang("")).toThrow();
    expect(() => persistedLang("null")).toThrow();
  });
});

describe("t — key × language → text", () => {
  afterEach(() => {
    setLanguage("en");
  });

  it("renders the EN text by default", () => {
    expect(lang.value).toBe("en");
    expect(t("time.yesterday")).toBe("yesterday");
    expect(t("dash.projectsTitle")).toBe("Projects");
  });

  it("interpolates the {name} parameters", () => {
    expect(t("time.minAgo", { n: 5 })).toBe("5 min ago");
    expect(t("scan.scanningMany", { n: 4 })).toBe("Scanning 4 projects");
    expect(t("scan.doneOf", { done: 12, total: 31 })).toBe("12 of 31 done");
    // Missing parameter: the template stays intact (never an "undefined").
    expect(t("time.minAgo")).toBe("{n} min ago");
  });

  it("renders in the current language — immediate change, no reload", () => {
    setLanguage("fr");
    expect(t("time.yesterday")).toBe("hier");
    expect(t("time.minAgo", { n: 2 })).toBe("il y a 2 min");
    setLanguage("de");
    expect(t("time.yesterday")).toBe("gestern");
    setLanguage("es");
    expect(t("time.yesterday")).toBe("ayer");
    setLanguage("it");
    expect(t("time.yesterday")).toBe("ieri");
  });

  it("every key renders a non-empty string in the five languages", () => {
    for (const language of LANGUAGES) {
      setLanguage(language.code);
      for (const key of Object.keys(en) as Array<keyof typeof en>) {
        const text = t(key);
        expect(text, `${key} in ${language.code}`).not.toBe("");
      }
    }
  });

  it("falls back to EN when a catalogue is partial (contract runtime fallback)", async () => {
    // ES catalogue missing one key, injected via module mock: in prod,
    // typing forbids it — the fallback exists for injected objects.
    vi.resetModules();
    vi.doMock("./catalogues/es", () => ({
      es: { ...esCatalogue, "time.yesterday": undefined },
    }));
    try {
      const i18n = await import("./index");
      const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
      i18n.setLanguage("es");
      expect(i18n.t("time.yesterday")).toBe("yesterday"); // EN fallback
      i18n.setLanguage("en");
      warn.mockRestore();
    } finally {
      vi.doUnmock("./catalogues/es");
      vi.resetModules();
    }
  });
});

describe("completeness — every language carries EXACTLY the EN keys", () => {
  const catalogues: Array<[string, Record<string, string>]> = [
    ["fr", fr],
    ["de", de],
    ["es", esCatalogue],
    ["it", itCatalogue],
  ];

  it("the EN keys are the contract (none missing, none extra)", () => {
    const enKeys = Object.keys(en).sort();
    expect(enKeys.length).toBeGreaterThan(300);
    for (const [name, catalogue] of catalogues) {
      expect(Object.keys(catalogue).sort(), `language ${name}`).toEqual(enKeys);
    }
  });

  it("the FR/DE/ES/IT templates carry the same {parameters} as EN", () => {
    const paramRe = /\{(\w+)\}/g;
    for (const [key, enText] of Object.entries(en)) {
      const enParams = [...enText.matchAll(paramRe)].map((m) => m[1]).sort();
      for (const [, catalogue] of catalogues) {
        const params = [...catalogue[key].matchAll(paramRe)]
          .map((m) => m[1])
          .sort();
        expect(params, `parameters of ${key}`).toEqual(enParams);
      }
    }
  });

  it("the five languages render the five endogenous labels via LANGUAGES", () => {
    expect(LANGUAGES.map((l) => l.label)).toEqual([
      "English",
      "Français",
      "Deutsch",
      "Español",
      "Italiano",
    ]);
  });
});

describe("LanguageProvider — immediate application in the tree", () => {
  afterEach(() => {
    setLanguage("en");
    document.body.innerHTML = "";
    document.documentElement.removeAttribute("lang");
  });

  /** Probe: renders `t(key)` via the context (the components' usage). */
  function Probe({ k }: { k: keyof typeof en }) {
    const translate = useT();
    return <p data-probe>{translate(k)}</p>;
  }

  /** Flushes microtasks AND preact effects (useEffect goes through rAF). */
  async function flush() {
    await new Promise((resolve) => setTimeout(resolve, 0));
    await new Promise((resolve) => requestAnimationFrame(() => resolve(null)));
    await new Promise((resolve) => setTimeout(resolve, 0));
  }

  it("a language change re-renders the UI immediately, without reload or URL movement", async () => {
    const urlBefore = window.location.href;
    const container = document.createElement("div");
    document.body.appendChild(container);
    render(
      <LanguageProvider>
        <Probe k="time.yesterday" />
      </LanguageProvider>,
      container,
    );
    await flush();
    expect(container.querySelector("[data-probe]")?.textContent).toBe(
      "yesterday",
    );
    expect(document.documentElement.lang).toBe("en");

    setLanguage("fr");
    await flush();
    expect(container.querySelector("[data-probe]")?.textContent).toBe("hier");
    expect(document.documentElement.lang).toBe("fr");
    expect(window.location.href).toBe(urlBefore);

    setLanguage("en");
    await flush();
    expect(container.querySelector("[data-probe]")?.textContent).toBe(
      "yesterday",
    );
  });
});

describe("persistence — dr.lang via the persistedSignal pattern", () => {
  it("setLanguage writes dr.lang and a fresh read finds it back", async () => {
    // Fresh instance on a stubbed storage: the write goes through the
    // persistedSignal pattern (the machinery is guarded by persisted-signal.test.ts).
    vi.resetModules();
    const store = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => void store.set(k, v),
      removeItem: (k: string) => void store.delete(k),
    });
    try {
      const i18n = await import("./index");
      i18n.setLanguage("de");
      expect(store.get("dr.lang")).toBe("de");

      // A freshly imported module (first launch, populated storage)
      // finds the persisted language back.
      vi.resetModules();
      const fresh = await import("./index");
      expect(fresh.lang.value).toBe("de");
      fresh.setLanguage("en");
      expect(store.get("dr.lang")).toBe("en");
    } finally {
      vi.unstubAllGlobals();
      vi.resetModules();
    }
  });
});

describe("SPEC-064 — the GitHub links in the catalogues", () => {
  const catalogues = {
    en,
    fr,
    de,
    es: esCatalogue,
    it: itCatalogue,
  };

  it("no gh.* / modal.* value carries a github.com/ path", () => {
    // Contract 9: the host alone may stay in prose; a PATH in a value
    // would be a hardcoded URL that diverges from the constants.
    for (const [code, catalogue] of Object.entries(catalogues)) {
      for (const [key, value] of Object.entries(catalogue)) {
        if (
          typeof value === "string" &&
          (key.startsWith("gh.") || key.startsWith("modal."))
        ) {
          expect(value, `${code}: ${key}`).not.toContain("github.com/");
        }
      }
    }
  });

  it("gh.subFlow and modal.flowCodeHint receive the URL as {url}", () => {
    for (const [code, catalogue] of Object.entries(catalogues)) {
      expect(catalogue["gh.subFlow"], code).toContain("{url}");
      expect(catalogue["modal.flowCodeHint"], code).toContain("{url}");
      expect(catalogue["gh.copiedStatus"], code).toContain("{url}");
    }
    expect(
      t("gh.subFlow", { url: "github.com/login/device" }),
    ).toContain("github.com/login/device");
    expect(t("gh.subFlow")).toContain("{url}");
  });

  it("the corrected hints no longer claim that nothing is opened", () => {
    // Contract 9: the link now opens the browser, so the old sentence
    // would be false.
    expect(en["gh.hintFlow"]).not.toContain("Nothing is opened");
    expect(en["modal.flowStep2"]).not.toContain("nothing is opened");
  });

  it("Session ended names the previous app registration; the copy keys exist", () => {
    expect(en["gh.sessionEndedBody"]).toContain("previous app registration");
    for (const [code, catalogue] of Object.entries(catalogues)) {
      expect(catalogue["gh.copy"], code).toBeTruthy();
      expect(catalogue["gh.copied"], code).toBeTruthy();
      expect(catalogue["gh.copyFailed"], code).toBeTruthy();
      expect(catalogue["gh.manageLink"], code).not.toContain("github.com/");
    }
  });
});
