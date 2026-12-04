/** Até esta versão, a escolha de "Always on top" ficava guardada no navegador. Agora o app a guarda:
 * a primeira abertura passa o valor guardado para ele, e só então o apaga. Se a janela trocar antes
 * de a resposta chegar, a próxima página vê a escolha feita e apaga o valor sozinha. */
async function moveAlwaysOnTopChoice() {
  const stored = storedAlwaysOnTop();
  if (stored === undefined) return;
  const { chosen } = await invoke("get_always_on_top");
  if (!chosen) {
    if (typeof stored !== "boolean") return;
    await invoke("set_always_on_top", { on: stored });
  }
  save("gui-features", null);
}
function storedAlwaysOnTop() {
  try {
    return JSON.parse(load("gui-features"))?.alwaysOnTop;
  } catch {}
}

/** A seção de funcionalidades opcionais da página General. Cada funcionalidade nova ganha uma linha aqui. */
async function featuresSettingsHtml() {
  // Só o app tem janela nativa e caffeinate; no navegador não há opcional a mostrar por enquanto.
  if (!TAURI?.window) return "";
  const [awake, background, alwaysOnTop] = await Promise.all([invoke("get_keep_awake"), invoke("get_background"), invoke("get_always_on_top")]);
  const row = (key, title, about, control, extra = "") => `<div class="side-setting" data-setting="${key}"><div><label for="feature-${key}">${title}</label><p class="meta">${about}</p>${extra}</div>${control}</div>`;
  const toggle = (key, on, title, about, extra = "") => row(key, title, about, `<label class="switch"><input type="checkbox" id="feature-${key}" aria-label="${title}"${on ? " checked" : ""}><span></span></label>`, extra);
  // A Linux desktop may have no tray, so this window is the only other place to quit.
  const quit = dictationPlatform() === "linux" ? row("quit", "Quit pinned", "Closing the window leaves pinned and its sessions running. Quitting ends the sessions and keeps them saved for the next launch.", `<button class="secondary" id="feature-quit">Quit</button>`, `<p class="error" id="quit-error"></p>`) : "";
  return `<section id="features-settings"><h2 class="looks-title">Optional features</h2>
    ${toggle("keepAwake", awake, `Keep this ${COMPUTER} awake`, `While this is on, the ${COMPUTER} and its display don't go to sleep, so sessions keep working when you step away. It turns off when you switch it off or quit pinned.`, `<p class="error" id="awake-error"></p>`)}
    ${toggle("alwaysOnTop", alwaysOnTop.on, "Always on top", `When off, pinned is a normal window. When on, it floats above other apps, even in their full-screen spaces. Switching opens the window again, and files attached but not yet sent and open browser pages are lost.`, `<p class="error" id="always-on-top-error"></p>`)}
    ${machineBackgroundHtml(LOCAL, { background })}
    ${quit}</section>`;
}
function bindFeaturesSettings() {
  const awake = document.getElementById("feature-keepAwake");
  if (awake) {
    awake.onchange = async () => {
      try {
        await invoke("set_keep_awake", { on: awake.checked });
        document.getElementById("awake-error").textContent = "";
      } catch (err) {
        awake.checked = !awake.checked;
        document.getElementById("awake-error").textContent = err;
      }
    };
  }
  const quitButton = document.getElementById("feature-quit");
  if (quitButton) {
    quitButton.onclick = async () => {
      try {
        await invoke("quit_app");
      } catch (err) {
        document.getElementById("quit-error").textContent = err;
      }
    };
  }
  const box = document.getElementById("feature-alwaysOnTop");
  if (!box) return;
  box.onchange = async () => {
    const on = box.checked;
    try {
      await invoke("set_always_on_top", { on });
      document.getElementById("always-on-top-error").textContent = "";
    } catch (err) {
      box.checked = !on;
      document.getElementById("always-on-top-error").textContent = err;
    }
  };
}
