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
if (window.__PINNED_WINDOW) moveAlwaysOnTopChoice().catch((e) => console.warn("always on top", e));

/** A seção de funcionalidades opcionais da página General. Cada funcionalidade nova ganha uma linha aqui. */
async function featuresSettingsHtml() {
  // Só o app tem janela nativa e caffeinate; no navegador não há opcional a mostrar por enquanto.
  if (!TAURI?.window) return "";
  const [awake, background, alwaysOnTop] = await Promise.all([invoke("get_keep_awake"), invoke("get_background"), invoke("get_always_on_top")]);
  const row = (key, title, about, control, extra = "") => `<div class="side-setting" data-setting="${key}"><div><label for="feature-${key}">${title}</label><p class="meta">${about}</p>${extra}</div>${control}</div>`;
  const toggle = (key, on, title, about, extra = "") => row(key, title, about, `<label class="switch"><input type="checkbox" id="feature-${key}" aria-label="${title}"${on ? " checked" : ""}><span></span></label>`, extra);
  return `<section id="features-settings"><h2 class="looks-title">Optional features</h2>
    ${toggle("keepAwake", awake, `Keep this ${COMPUTER} awake`, `While this is on, the ${COMPUTER} and its display don't go to sleep, so sessions keep working when you step away. It turns off when you switch it off or quit pinned.`, `<p class="error" id="awake-error"></p>`)}
    ${toggle("alwaysOnTop", alwaysOnTop.on, "Always on top", `When off, pinned is a normal window. When on, it floats above other apps, even in their full-screen spaces. Switching opens the window again, and files attached but not yet sent and open browser pages are lost.`, `<p class="error" id="always-on-top-error"></p>`)}
    ${machineBackgroundHtml(LOCAL, { background })}</section>`;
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
