import { render } from "preact";
import { App } from "./App";

// Legacy CSS carried verbatim — tokens first (SPEC-006), then base, layout,
// components, breakpoints; skeleton.css is the ONLY addition (mandated
// states: loading skeletons).
import "./styles/tokens.css";
import "./styles/base.css";
import "./styles/layout.css";
import "./styles/components.css";
import "./styles/settings.css";
import "./styles/responsive.css";
import "./styles/skeleton.css";

render(
  <App />,
  document.getElementById("app")!,
);
