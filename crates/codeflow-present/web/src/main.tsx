import { render } from "preact";
import { Chrome, type ReviewDraft } from "./chrome";
import { loadServiceDraft } from "./draft-store";
import { CHROME_ROOT_ID, DOCUMENT_ROOT_ID, readChromeConfig } from "./contracts";
import { enhanceDocument } from "./enhance";
import { enhanceForms } from "./forms";
import "./styles.css";
import "./figure.css";
import "./review-draft.css";

void import("./fonts").then(({ installFonts }) => installFonts());

const chromeRoot = document.getElementById(CHROME_ROOT_ID);
const documentRoot = document.getElementById(DOCUMENT_ROOT_ID);

if (!(chromeRoot instanceof HTMLElement) || !(documentRoot instanceof HTMLElement)) {
  throw new Error("cf-present document and chrome roots are required");
}

const config = readChromeConfig(chromeRoot);
enhanceDocument(documentRoot);
enhanceForms(documentRoot, config);
// The unsent draft the service keeps (A1) is read before the review panel
// starts, so the panel starts with it. After a failed load the panel starts
// with this tab's copy and loads again until the service answers (R2).
void loadServiceDraft<ReviewDraft>().then((load) => render(
  <Chrome config={config} documentRoot={documentRoot}
    stored={load.state === "loaded" ? load.stored : null} loadFailed={load.state === "failed"} />,
  chromeRoot,
));

if (document.querySelector("#cf-stage-measuring")) void import("./stage-measuring").then(({ measureExportStages }) => measureExportStages())
  .catch(() => { document.documentElement.dataset.cfStagesMeasured = "failed"; });
