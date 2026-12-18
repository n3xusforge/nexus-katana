import { useEffect } from "preact/hooks";
import { useRoute } from "preact-iso";
import { useT } from "../i18n";

/** 404 route — same visual block as the old app's 404 page (the HTTP
 *  404 status on the server side is carried by the binary's SPA fallback). */
export default function NotFoundRoute() {
  const t = useT();
  useRoute(); // subscribes to the current route (re-render at every navigation)

  useEffect(() => {
    document.title = t("titles.notFound");
  }, [t]);

  return (
    <div class="not-found">
      <h1>{t("shell.notFoundTitle")}</h1>
      <p>{t("shell.notFoundBody")}</p>
      <a href="/" class="back-link">{t("shell.backToDashboard")}</a>
    </div>
  );
}
