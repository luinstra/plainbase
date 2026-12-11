"use strict";

const { invoke } = window.__TAURI__.core;

const byId = (id) => document.getElementById(id);
const status = byId("status");
const buttons = [byId("choose"), byId("retry"), byId("save")];

function showError(error) {
  status.textContent = String(error);
}

// Save, Retry and a chosen folder relaunch the app, so success needs no message.
async function run(command, args) {
  status.textContent = "";
  buttons.forEach((button) => (button.disabled = true));
  try {
    await invoke(command, args);
  } catch (error) {
    showError(error);
  } finally {
    buttons.forEach((button) => (button.disabled = false));
  }
}

function render(state) {
  for (const section of document.querySelectorAll("section[data-for]")) {
    section.hidden = section.dataset.for !== state.mode;
  }
  byId("message").textContent = state.message ?? "";
  const stderr = byId("stderr");
  stderr.textContent = state.stderr ?? "";
  stderr.hidden = !state.stderr;
  byId("first-run-config").textContent = state.configPath;
  byId("error-config").textContent = state.configPath;
  byId("settings-path").textContent = state.settingsPath;
  byId("remote-url").value = state.remoteUrl;
  // Disabled in the HTML until now, so an early Save cannot store an empty URL over the real one.
  [...buttons, byId("remote-url")].forEach((control) => (control.disabled = false));
  const primary = { "first-run": "choose", error: "retry" }[state.mode] ?? "remote-url";
  byId(primary).focus();
}

byId("choose").addEventListener("click", () => run("choose_content_dir"));
byId("retry").addEventListener("click", () => run("retry"));
byId("remote").addEventListener("submit", (event) => {
  event.preventDefault();
  run("save_remote_url", { url: byId("remote-url").value });
});

invoke("settings_state").then(render, showError);
