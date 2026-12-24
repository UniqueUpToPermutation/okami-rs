// @ts-check
// Runs in the projects page webview. Renders what the extension sends
// ({type: "state", ...}) and posts the user's actions back. All file
// work happens in the extension.
"use strict";

// @ts-ignore: provided by VS Code inside webviews.
const vscode = acquireVsCodeApi();
const $ = (id) => /** @type {HTMLElement} */ (document.getElementById(id));
const nameInput = /** @type {HTMLInputElement} */ ($("name"));
const locationInput = /** @type {HTMLInputElement} */ ($("location"));
let state = { projects: [], projectsFolder: "", source: null, busy: false, error: null };
/** Has the user edited the location by hand? Then stop deriving it from the name. */
let locationEdited = false;

function slug(name) {
  return name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "") || "okami-project";
}

function joinPath(folder, child) {
  const sep = folder.includes("\\") && !folder.includes("/") ? "\\" : "/";
  return folder.replace(/[\\/]+$/, "") + sep + child;
}

function suggestLocation() {
  if (!locationEdited) {
    locationInput.value = joinPath(state.projectsFolder, slug(nameInput.value || "new-project"));
  }
}

function el(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  Object.assign(node, props);
  for (const child of children) node.append(child);
  return node;
}

function render() {
  $("folder").textContent = state.projectsFolder;
  $("create").toggleAttribute("disabled", state.busy || !nameInput.value.trim());
  $("busy").style.display = state.busy ? "inline" : "none";
  $("source").textContent =
    "A new project is a git repository with okami (from GitHub) as its .okami submodule." +
    (state.source ? ` Created with okami's tool in ${state.source}.` : " You'll be asked for an okami folder to run okami's tool from.");
  suggestLocation();

  const list = $("projects");
  list.replaceChildren();
  if (state.projects.length === 0) {
    list.append(el("p", { className: "empty", textContent: "No projects yet. Create one above." }));
  }
  for (const p of state.projects) {
    const actions = el("div", { className: "actions" });
    const button = (label, action, title, primary = false) => {
      const b = el("button", { textContent: label, title, className: primary ? "primary" : "secondary" });
      b.addEventListener("click", () => vscode.postMessage({ type: action, path: p.path }));
      actions.append(b);
    };
    const current = p.current;
    const fetchable = p.exists && p.okami !== "ready";
    if (p.exists) {
      if (current) {
        button("Show in Explorer", "open", "Reveal it in the Explorer", true);
        button("Run", "run", "cargo run -p app in a terminal");
        button("Build Content", "buildContent", "Compile what changed in content/ into target/content/, in a terminal");
        if (fetchable) button("Fetch okami", "fetchOkami", "Check out (or add) its .okami submodule, in a terminal");
      } else {
        button("Open", "open", "Open it in this window (one project per window)", true);
      }
      button("Reveal", "reveal", "Show the folder in the file manager");
    }
    if (p.recent && !current) button("Forget", "forget", "Remove from the recent projects list");
    const modules = p.modules.length ? p.modules.join(" · ") : "no modules";
    const warning =
      p.okami === "notCheckedOut"
        ? "Its okami (the .okami submodule) isn't checked out: it won't build until it is."
        : "It has no okami submodule: it won't build until it has one.";
    list.append(
      el(
        "div",
        { className: "project" + (p.exists ? "" : " missing") + (current ? " current" : "") },
        el("div", { className: "title" }, el("span", { textContent: p.name }), current ? el("span", { className: "badge", textContent: "open" }) : ""),
        el("div", { className: "path", textContent: p.exists ? p.path : `${p.path} (missing)` }),
        el("div", { className: "modules", textContent: p.exists ? `modules: ${modules}` : "" }),
        fetchable ? el("div", { className: "warning", textContent: warning }) : "",
        actions,
      ),
    );
  }
}

window.addEventListener("message", (event) => {
  if (event.data.type === "state") {
    state = event.data;
    render();
  }
});

nameInput.addEventListener("input", render);
locationInput.addEventListener("input", () => (locationEdited = true));
$("browse").addEventListener("click", () => vscode.postMessage({ type: "browse", location: locationInput.value }));
$("refresh").addEventListener("click", () => vscode.postMessage({ type: "refresh" }));
$("changeFolder").addEventListener("click", () => vscode.postMessage({ type: "changeFolder" }));
$("add").addEventListener("click", () => vscode.postMessage({ type: "addExisting" }));
$("form").addEventListener("submit", (event) => {
  event.preventDefault();
  vscode.postMessage({ type: "create", name: nameInput.value.trim(), location: locationInput.value.trim() });
});
// The extension answers "browse" with the chosen folder.
window.addEventListener("message", (event) => {
  if (event.data.type === "location") {
    locationEdited = true;
    locationInput.value = event.data.location;
  }
});

vscode.postMessage({ type: "ready" });
