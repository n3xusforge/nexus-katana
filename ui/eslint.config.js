import globals from "globals";
import tseslint from "typescript-eslint";

export default tseslint.config(
  // ts-rs DTOs are generated (SPEC-005): never edited, never linted.
  { ignores: ["dist/", "coverage/", "node_modules/", "src/lib/generated/"] },
  {
    files: ["**/*.{ts,tsx}"],
    extends: [...tseslint.configs.recommended],
    languageOptions: {
      globals: { ...globals.browser },
    },
    rules: {
      "@typescript-eslint/no-explicit-any": "error",
      "@typescript-eslint/no-unused-vars": [
        "error",
        { argsIgnorePattern: "^_", varsIgnorePattern: "^_" },
      ],
    },
  },
);
