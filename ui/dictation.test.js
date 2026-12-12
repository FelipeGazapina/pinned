import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

function memoryStorage(entries = {}) {
  const items = new Map(Object.entries(entries));
  return { getItem: (key) => items.get(key) ?? null, setItem: (key, value) => items.set(key, String(value)), items };
}

function loadDictation({ language = "en-US", localStorage = memoryStorage() } = {}) {
  const src = readFileSync(new URL("./gui-dictation.js", import.meta.url), "utf8");
  const start = src.indexOf("const DICTATION_LANGUAGES");
  const end = src.indexOf("/** One transcript from either engine");
  const context = { navigator: { language }, localStorage };
  vm.createContext(context);
  vm.runInContext(`${src.slice(start, end)}`, context);
  return context;
}

test("with nothing chosen, the Mac's language picks the dictation locale", () => {
  assert.equal(loadDictation({ language: "pt-PT" }).dictationLocale(), "pt-BR");
  assert.equal(loadDictation({ language: "en-GB" }).dictationLocale(), "en-US");
  assert.equal(loadDictation({ language: "fr-FR" }).dictationLocale(), "en-US");
});

test("a remembered choice wins over the Mac's language", () => {
  const storage = memoryStorage({ "dictation-locale": "pt-BR" });
  assert.equal(loadDictation({ language: "en-US", localStorage: storage }).dictationLocale(), "pt-BR");
  const unknown = memoryStorage({ "dictation-locale": "fr-FR" });
  assert.equal(loadDictation({ language: "en-US", localStorage: unknown }).dictationLocale(), "en-US");
});

const MIC_DENIED = {
  action: "explain",
  settings: "microphone",
  message: "pinned isn't allowed to use Microphone. Turn on pinned under Privacy & Security > Microphone in System Settings, then click the mic again.",
};

test("a permission macOS hasn't asked about yet makes the click show the system prompt", () => {
  const { dictationPermissionAction } = loadDictation();
  assert.deepEqual({ ...dictationPermissionAction({ microphone: "notDetermined", speechRecognition: "notDetermined" }) }, { action: "prompt" });
  assert.deepEqual({ ...dictationPermissionAction({ microphone: "notDetermined", speechRecognition: "granted" }) }, { action: "prompt" });
  assert.deepEqual({ ...dictationPermissionAction({ microphone: "granted", speechRecognition: "notDetermined" }) }, { action: "prompt" });
});

test("both permissions granted make the click record", () => {
  const { dictationPermissionAction } = loadDictation();
  assert.deepEqual({ ...dictationPermissionAction({ microphone: "granted", speechRecognition: "granted" }) }, { action: "record" });
});

test("a denied or restricted permission is named, with its own System Settings pane", () => {
  const { dictationPermissionAction } = loadDictation();
  assert.deepEqual({ ...dictationPermissionAction({ microphone: "denied", speechRecognition: "granted" }) }, MIC_DENIED);
  assert.deepEqual({ ...dictationPermissionAction({ microphone: "granted", speechRecognition: "denied" }) }, {
    action: "explain",
    settings: "speechRecognition",
    message: "pinned isn't allowed to use Speech Recognition. Turn on pinned under Privacy & Security > Speech Recognition in System Settings, then click the mic again.",
  });
  assert.deepEqual({ ...dictationPermissionAction({ microphone: "restricted", speechRecognition: "granted" }) }, {
    action: "explain",
    settings: "microphone",
    message: "Microphone is restricted on this Mac, so pinned can't use it. Screen Time or a profile set by your organization controls this.",
  });
  // Both off: the Microphone first; once it's on, the next click names Speech Recognition.
  assert.deepEqual({ ...dictationPermissionAction({ microphone: "denied", speechRecognition: "denied" }) }, MIC_DENIED);
  // A denial outranks a pending prompt, which would never come.
  assert.deepEqual({ ...dictationPermissionAction({ microphone: "denied", speechRecognition: "notDetermined" }) }, MIC_DENIED);
});

test("every click asks macOS again, so a denial explains itself on the second click too", async () => {
  const { dictationPermissionGate } = loadDictation();
  const answers = [
    { microphone: "denied", speechRecognition: "granted" },
    { microphone: "denied", speechRecognition: "granted" },
    { microphone: "granted", speechRecognition: "granted" },
  ];
  let asked = 0;
  const ask = async () => answers[asked++];
  assert.deepEqual({ ...(await dictationPermissionGate(ask)) }, MIC_DENIED);
  assert.deepEqual({ ...(await dictationPermissionGate(ask)) }, MIC_DENIED);
  // Turned on in System Settings: the next click records, with no restart.
  assert.deepEqual({ ...(await dictationPermissionGate(ask)) }, { action: "record" });
  assert.equal(asked, 3);
});

test("a failed permission check still starts the helper, which reports its own error", async () => {
  const { dictationPermissionGate } = loadDictation();
  assert.deepEqual({ ...(await dictationPermissionGate(async () => Promise.reject(new Error("no helper")))) }, { action: "prompt" });
});

test("a browser that blocked the microphone gets told how to unblock it", () => {
  const { webMicBlockedMessage } = loadDictation();
  assert.equal(
    webMicBlockedMessage("NotAllowedError"),
    "Your browser blocked the microphone for this site. Click the lock or site settings icon in the address bar, allow the microphone, then click the mic again.",
  );
  assert.equal(webMicBlockedMessage("NotFoundError"), null);
});

test("the language button cycles English, Portuguese, English and remembers it", () => {
  const storage = memoryStorage();
  const dictation = loadDictation({ language: "en-US", localStorage: storage });
  assert.equal(dictation.cycleDictationLocale(), "pt-BR");
  assert.equal(storage.items.get("dictation-locale"), "pt-BR");
  assert.equal(loadDictation({ language: "en-US", localStorage: storage }).dictationLocale(), "pt-BR");
  assert.equal(dictation.cycleDictationLocale(), "en-US");
  assert.equal(dictation.dictationLocale(), "en-US");
  assert.equal(storage.items.get("dictation-locale"), "en-US");
});

test("cycling still works when storage throws", () => {
  const broken = { getItem() { throw new Error("denied"); }, setItem() { throw new Error("denied"); } };
  const dictation = loadDictation({ language: "en-US", localStorage: broken });
  assert.equal(dictation.dictationLocale(), "en-US");
  assert.equal(dictation.cycleDictationLocale(), "pt-BR");
  assert.equal(dictation.dictationLocale(), "pt-BR");
});

test("the button shows the chosen language", () => {
  const dictation = loadDictation({ language: "pt-BR" });
  assert.equal(dictation.dictationLanguage().label, "PT");
  assert.equal(dictation.dictationLanguage().name, "Português");
});

test("english fillers drop but meaning stays", () => {
  const { dictationCleanup } = loadDictation();
  assert.equal(
    dictationCleanup("um so we should uh refactor the user service"),
    "so we should refactor the user service",
  );
});

test("portuguese keeps 'um' (it means a/one)", () => {
  const { dictationCleanup } = loadDictation();
  assert.equal(dictationCleanup("encontrei um bug no deploy", "pt-BR"), "encontrei um bug no deploy");
});

test("hallucinations on silence become nothing", () => {
  const { dictationCleanup } = loadDictation();
  assert.equal(dictationCleanup("Thank you."), "");
  assert.equal(dictationCleanup("Obrigado."), "");
});

test("case phrases become identifiers", () => {
  const { dictationCleanup } = loadDictation();
  assert.equal(dictationCleanup("rename it to snake case max retry count"), "rename it to max_retry_count");
  assert.equal(dictationCleanup("call it camel case fetch user"), "call it fetchUser");
});

test("spoken file shapes become paths", () => {
  const { dictationCleanup } = loadDictation();
  assert.equal(dictationCleanup("put it in utils dot ts"), "put it in utils.ts");
  assert.equal(dictationCleanup("push to feature slash login"), "push to feature/login");
  assert.equal(dictationCleanup("run git push dash dash force"), "run git push --force");
});

test("prose dots survive", () => {
  const { dictationCleanup } = loadDictation();
  assert.equal(dictationCleanup("I agree. Dot. Next topic"), "I agree. Dot. Next topic");
});

test("glossary fixes dev terms without rewording", () => {
  const { dictationCleanup } = loadDictation();
  assert.equal(dictationCleanup("check cube control get pods"), "check kubectl get pods");
  assert.equal(dictationCleanup("open a pool request on get hub"), "open a pull request on GitHub");
});

test("joining phrases spaces them once", () => {
  const { joinDictation } = loadDictation();
  assert.equal(joinDictation("deploy Friday", "and run tests"), "deploy Friday and run tests");
  assert.equal(joinDictation("", "hello"), "hello");
  assert.equal(joinDictation("done", ""), "done");
});

test("a phrase dictated mid-text lands at the caret, spaced on both sides", () => {
  const { placeDictation } = loadDictation();
  const placed = placeDictation("fix the bug today", null, [8, 8], "login");
  assert.equal(placed.value, "fix the login bug today");
  assert.deepEqual([...placed.selection], [13, 13]);
});

test("a phrase dictated at the start or the end spaces only the side that has text", () => {
  const { placeDictation } = loadDictation();
  const start = placeDictation("run the tests", null, [0, 0], "please");
  assert.equal(start.value, "please run the tests");
  assert.deepEqual([...start.selection], [6, 6]);
  const end = placeDictation("run the tests", null, [13, 13], "and deploy");
  assert.equal(end.value, "run the tests and deploy");
  assert.deepEqual([...end.selection], [24, 24]);
});

test("no space goes before punctuation or where one already is", () => {
  const { placeDictation } = loadDictation();
  assert.equal(placeDictation("ship it. ", null, [9, 9], "Then rest").value, "ship it. Then rest");
  assert.equal(placeDictation("ship it", null, [7, 7], ", then rest").value, "ship it, then rest");
  assert.equal(placeDictation("ship .", null, [4, 4], "now").value, "ship now .");
  assert.equal(placeDictation("a b", null, [1, 1], "x").value, "a x b");
  assert.equal(placeDictation("ab", null, [1, 1], "x").value, "a x b");
});

test("dictating over a selection replaces it", () => {
  const { placeDictation } = loadDictation();
  const placed = placeDictation("use the old name here", null, [8, 16], "new name");
  assert.equal(placed.value, "use the new name here");
  assert.deepEqual([...placed.selection], [16, 16]);
});

test("each interim result replaces the last one in place, then the final one stays", () => {
  const { placeDictation } = loadDictation();
  let placed = placeDictation("fix the bug", null, [7, 7], "log");
  assert.equal(placed.value, "fix the log bug");
  placed = placeDictation(placed.value, placed.span, placed.selection, "login page");
  assert.equal(placed.value, "fix the login page bug");
  assert.deepEqual([...placed.selection], [18, 18]);
  const next = placeDictation(placed.value, null, placed.selection, "and");
  assert.equal(next.value, "fix the login page and bug");
});

test("a caret the user moved away keeps its place while the phrase grows", () => {
  const { placeDictation } = loadDictation();
  const first = placeDictation("one two", null, [3, 3], "and a");
  assert.equal(first.value, "one and a two");
  const before = placeDictation(first.value, first.span, [0, 0], "and a half");
  assert.equal(before.value, "one and a half two");
  assert.deepEqual([...before.selection], [0, 0]);
  const after = placeDictation(first.value, first.span, [13, 13], "and a half");
  assert.deepEqual([...after.selection], [18, 18]);
});

function loadDictationButton({ tauri, isMac }) {
  const src = readFileSync(new URL("./gui-dictation.js", import.meta.url), "utf8");
  const head = src.slice(src.indexOf("const DICTATION_LANGUAGES"), src.indexOf("/** One transcript from either engine"));
  const button = {
    dataset: {},
    attrs: {},
    disabled: false,
    title: "",
    setAttribute(name, value) { this.attrs[name] = String(value); },
  };
  const lang = { ...button, dataset: {}, attrs: {}, setAttribute(name, value) { this.attrs[name] = String(value); } };
  const document = { getElementById: (id) => (id === "composer-dictate" ? button : id === "composer-dictate-lang" ? lang : null) };
  const context = {
    navigator: { language: "en-US" },
    localStorage: memoryStorage(),
    document,
    composer: { dataset: {} },
    TAURI: tauri ? {} : null,
    IS_MAC: isMac,
    dictationState: { want: false },
    liveDictation: () => null,
  };
  vm.createContext(context);
  vm.runInContext(`${head}\nrenderDictationButton();`, context);
  return { button, context };
}

test("the desktop app on Linux keeps the dictate button visible but disabled, saying why", () => {
  const { button } = loadDictationButton({ tauri: true, isMac: false });
  assert.equal(button.disabled, true);
  assert.equal(button.title, "Dictation needs macOS");
  assert.equal(button.attrs["aria-label"], "Dictation needs macOS");
});

test("the desktop app on a Mac keeps dictation enabled with the fn hint", () => {
  const { button } = loadDictationButton({ tauri: true, isMac: true });
  assert.equal(button.disabled, false);
  assert.equal(button.title, "Dictate with your voice (fn)");
});

test("the web UI on Linux keeps dictation enabled for the browser's engine", () => {
  const { button } = loadDictationButton({ tauri: false, isMac: false });
  assert.equal(button.disabled, false);
  assert.equal(button.title, "Dictate with your voice");
});

/** The whole module against a textarea stand-in: results arrive through onDictationResult, and the
 * user acts through the prompt's real listeners, one key at a time. */
function loadComposer(initial = "") {
  const src = readFileSync(new URL("./gui-dictation.js", import.meta.url), "utf8");
  const listeners = {};
  const prompt = {
    text: initial,
    selectionStart: initial.length,
    selectionEnd: initial.length,
    style: { height: "", minHeight: "" },
    clientHeight: 208,
    scrollTop: 0,
    get scrollHeight() {
      const lines = this.text.split("\n").length;
      const min = this.style.minHeight === "0px" ? 0 : 78;
      const height = this.style.height === "0px" ? 0 : this.clientHeight;
      return Math.max(lines * 20, min, height);
    },
    get value() { return this.text; },
    set value(next) {
      this.text = next;
      this.selectionStart = this.selectionEnd = next.length;
    },
    setSelectionRange(start, end) {
      this.selectionStart = start;
      this.selectionEnd = end;
    },
    addEventListener(type, listener) {
      (listeners[type] ??= []).push(listener);
    },
    focus() {},
  };
  const fire = (type, event = {}) => {
    for (const listener of listeners[type] ?? []) listener(event);
  };
  const context = {
    navigator: { language: "en-US" },
    localStorage: memoryStorage(),
    document: { getElementById: () => null },
    composer: { dataset: {} },
    composerNote: { textContent: "" },
    prompt,
    TAURI: null,
    IS_MAC: true,
    active: null,
    account: null,
    window: { SpeechRecognition: class { start() {} stop() {} } },
    autosize() {},
    saveDraft() {},
    showComposerNote() {},
    addEventListener() {},
    getComputedStyle: () => ({ lineHeight: "20px" }),
  };
  vm.createContext(context);
  vm.runInContext(`${src}\ndictationState.want = true; dictationState.locale = "en-US";`, context);
  const heard = (text, final = false) => context.onDictationResult(text, final);
  /** A click that puts the caret at `start`, or selects up to `end`. */
  const click = (start, end = start) => {
    fire("pointerdown");
    prompt.setSelectionRange(start, end);
  };
  /** The caret moved with the arrow keys to `at`. */
  const arrow = (at) => {
    fire("keydown", { key: at < prompt.selectionStart ? "ArrowLeft" : "ArrowRight" });
    prompt.setSelectionRange(at, at);
  };
  /** One edit as the textarea makes it: the selection, or `[start, end]` when nothing is selected,
   * becomes `text`, and the caret lands after it. */
  const edit = (text, start, end) => {
    fire("beforeinput");
    const value = prompt.value;
    prompt.value = value.slice(0, start) + text + value.slice(end);
    prompt.setSelectionRange(start + text.length, start + text.length);
    fire("input");
  };
  /** Types `text` at the caret, one key at a time, the first key replacing any selection. */
  const type = (text) => {
    for (const key of text) edit(key, prompt.selectionStart, prompt.selectionEnd);
  };
  /** Backspace: deletes the selection, or the character before the caret. */
  const backspace = () => {
    const { selectionStart: start, selectionEnd: end } = prompt;
    edit("", start === end ? start - 1 : start, end);
  };
  const caret = () => [prompt.selectionStart, prompt.selectionEnd];
  const startDictation = () => context.startDictation();
  const stopDictation = () => context.stopDictation();
  const retarget = () => context.dictationRetarget();
  return { prompt, heard, click, arrow, type, backspace, caret, fire, startDictation, stopDictation, retarget };
}

test("typing after the provisional phrase keeps the typed text and the final phrase replaces the provisional one", () => {
  const { prompt, heard, type, caret } = loadComposer();
  heard("hello wor");
  type(" and more");
  assert.equal(prompt.value, "hello wor and more");
  heard("hello world", true);
  assert.equal(prompt.value, "hello world and more");
  assert.deepEqual(caret(), [20, 20]);
  heard("next", true);
  assert.equal(prompt.value, "hello world and more next");
});

test("typing after the provisional phrase lets the growing interim results keep replacing it", () => {
  const { prompt, heard, type } = loadComposer();
  heard("hello");
  type(" team");
  heard("hello world");
  assert.equal(prompt.value, "hello world team");
  heard("hello world again", true);
  assert.equal(prompt.value, "hello world again team");
  heard("bye");
  heard("bye now", true);
  assert.equal(prompt.value, "hello world again team bye now");
});

test("typing before the provisional phrase stays where it was typed while the phrase grows", () => {
  const { prompt, heard, click, type, caret } = loadComposer("note:");
  heard("please check");
  assert.equal(prompt.value, "note: please check");
  click(0);
  type("A ");
  heard("please check the logs");
  assert.equal(prompt.value, "A note: please check the logs");
  assert.deepEqual(caret(), [2, 2]);
  heard("please check the logs now", true);
  assert.equal(prompt.value, "A note: please check the logs now");
  assert.deepEqual(caret(), [2, 2]);
});

test("typing inside the provisional phrase keeps the edit, and the rest of the phrase and the next one follow it", () => {
  const { prompt, heard, click, type } = loadComposer();
  heard("hello wor");
  click(5);
  type(",");
  assert.equal(prompt.value, "hello, wor");
  heard("hello world how");
  assert.equal(prompt.value, "hello, world how");
  heard("hello world how are you", true);
  assert.equal(prompt.value, "hello, world how are you");
  heard("next");
  assert.equal(prompt.value, "hello, world how are you next");
});

test("after an edit inside the phrase, a reworded transcript still replaces the words the user did not touch", () => {
  const { prompt, heard, click, type } = loadComposer();
  heard("hello wor");
  click(5);
  type(",");
  heard("yellow world how");
  assert.equal(prompt.value, "hello, world how");
  heard("yellow world how are you", true);
  assert.equal(prompt.value, "hello, world how are you");
});

test("text the code put in the prompt drops the live phrase, so the next result lands at the caret", () => {
  const { prompt, heard, type } = loadComposer();
  heard("hello");
  prompt.value = "a draft";
  type(" here");
  heard("hello world");
  assert.equal(prompt.value, "a draft here hello world");
});

test("selecting a dictated word and retyping it key by key keeps the typed word whole", () => {
  const { prompt, heard, click, type, caret } = loadComposer();
  heard("hello wor");
  click(6, 9);
  type("wo");
  heard("hello world how");
  assert.equal(prompt.value, "hello wo how");
  assert.deepEqual(caret(), [8, 8]);
  type("rld");
  heard("hello world how are you", true);
  assert.equal(prompt.value, "hello world how are you");
});

test("deleting the provisional phrase writes no fragment of it back", () => {
  const { prompt, heard, click, backspace } = loadComposer();
  heard("hello wor");
  click(0, 9);
  backspace();
  assert.equal(prompt.value, "");
  heard("hello world");
  assert.equal(prompt.value, "");
  heard("hello world how are you", true);
  assert.equal(prompt.value, "how are you");
});

test("backspacing into the provisional phrase writes no fragment of the word it cut", () => {
  const { prompt, heard, backspace } = loadComposer();
  heard("hello wor");
  backspace();
  backspace();
  backspace();
  assert.equal(prompt.value, "hello ");
  heard("hello world");
  assert.equal(prompt.value, "hello ");
  heard("hello world how", true);
  assert.equal(prompt.value, "hello how");
});

test("a sentence the engine ends after the user's edit stays spaced from it", () => {
  const { prompt, heard, click, type } = loadComposer();
  heard("hello world");
  click(5);
  type(",");
  heard("hello world. How are you", true);
  assert.equal(prompt.value, "hello, world. How are you");
});

test("a comma the engine adds after the words the user edited keeps the next word spaced", () => {
  const { prompt, heard, type } = loadComposer();
  heard("hello");
  type("!");
  heard("hello, how are you", true);
  assert.equal(prompt.value, "hello! how are you");
});

test("a leftover word that alone sounds like silence is still written", () => {
  const { prompt, heard, click, type } = loadComposer();
  heard("hello there");
  click(5);
  type(",");
  heard("hello there thanks", true);
  assert.equal(prompt.value, "hello, there thanks");
  const other = loadComposer();
  other.heard("see");
  other.type(",");
  other.heard("see you", true);
  assert.equal(other.prompt.value, "see, you");
});

test("typing right after a phrase dictated mid-text keeps the user's text and the words after it whole", () => {
  const { prompt, heard, click, type } = loadComposer("say bar");
  click(4);
  heard("hello wor");
  assert.equal(prompt.value, "say hello wor bar");
  type(",");
  assert.equal(prompt.value, "say hello wor, bar");
  heard("hello world how");
  assert.equal(prompt.value, "say hello wor, how bar");
  heard("hello world how are you", true);
  assert.equal(prompt.value, "say hello wor, how are you bar");
});

test("typing a new word right after a phrase dictated mid-text lets the phrase keep growing before it", () => {
  const { prompt, heard, click, type } = loadComposer("say bar");
  click(4);
  heard("hello wor");
  type(" ok");
  assert.equal(prompt.value, "say hello wor ok bar");
  heard("hello world", true);
  assert.equal(prompt.value, "say hello world ok bar");
});

test("editing inside a phrase dictated mid-text keeps the text after it whole", () => {
  const { prompt, heard, click, type } = loadComposer("say bar");
  click(4);
  heard("hello wor");
  click(9);
  type(",");
  assert.equal(prompt.value, "say hello, wor bar");
  heard("hello world how", true);
  assert.equal(prompt.value, "say hello, world how bar");
});

test("deleting from inside the provisional phrase into the text after it writes only the new words", () => {
  const { prompt, heard, click, backspace } = loadComposer("say bar");
  click(4);
  heard("hello wor");
  click(10, 17);
  backspace();
  assert.equal(prompt.value, "say hello ");
  heard("hello world how", true);
  assert.equal(prompt.value, "say hello how");
});

test("deleting from before the provisional phrase into it leaves the words after the deletion live", () => {
  const { prompt, heard, click, backspace } = loadComposer("say ");
  heard("hello big wor");
  click(2, 8);
  backspace();
  assert.equal(prompt.value, "sao big wor");
  heard("hello big world", true);
  assert.equal(prompt.value, "sao big world");
});

test("typing where the next phrase starts never splits the typed word", () => {
  const { prompt, heard, type, caret } = loadComposer();
  heard("hello", true);
  type(" wor");
  heard("next");
  assert.equal(prompt.value, "hello wor next");
  assert.deepEqual(caret(), [9, 9]);
  type("ld");
  heard("next one", true);
  assert.equal(prompt.value, "hello world next one");
});

test("a click elsewhere and typing there sends the next phrase after the typed text", () => {
  const { prompt, heard, click, type, caret } = loadComposer();
  heard("hello world", true);
  click(0);
  type("so ");
  assert.equal(prompt.value, "so hello world");
  heard("next", true);
  assert.equal(prompt.value, "so next hello world");
  heard("again", true);
  assert.equal(prompt.value, "so next again hello world");
  assert.deepEqual(caret(), [13, 13]);
});

test("a click sends the next phrase to the caret", () => {
  const { prompt, heard, click, caret } = loadComposer();
  heard("hello world", true);
  click(0);
  heard("so", true);
  assert.equal(prompt.value, "so hello world");
  assert.deepEqual(caret(), [2, 2]);
  heard("then");
  assert.equal(prompt.value, "so then hello world");
});

test("an arrow key sends the next phrase to the caret, even one pressed while a phrase was provisional", () => {
  const { prompt, heard, arrow } = loadComposer();
  heard("hello wor");
  arrow(0);
  heard("hello world", true);
  assert.equal(prompt.value, "hello world");
  heard("so");
  assert.equal(prompt.value, "so hello world");
});

test("a click inside the provisional phrase to fix it does not move where the next phrase goes", () => {
  const { prompt, heard, click, type } = loadComposer();
  heard("hello wor");
  click(5);
  type(",");
  heard("hello world", true);
  heard("next", true);
  assert.equal(prompt.value, "hello, world next");
});

test("after stopping and restarting dictation, an input with a stale beforeinput from before the restart writes the whole next phrase at the caret", async () => {
  const { prompt, heard, fire, stopDictation, startDictation } = loadComposer();
  heard("hello");
  fire("beforeinput");
  stopDictation();
  await startDictation();
  prompt.value = "hello!";
  prompt.setSelectionRange(6, 6);
  fire("input");
  heard("new phrase", true);
  assert.equal(prompt.value, "hello! new phrase");
});

test("after retargeting dictation, an input with a stale beforeinput from before the retarget writes the next phrase at the caret without overwriting earlier text", () => {
  const { prompt, heard, fire, retarget } = loadComposer();
  heard("hello");
  fire("beforeinput");
  retarget();
  prompt.value = "hello ";
  prompt.setSelectionRange(6, 6);
  fire("input");
  heard("new phrase", true);
  assert.equal(prompt.value, "hello new phrase");
});

test("after a dictation result replaces the live phrase, an input with an earlier beforeinput writes the next phrase at the caret without overwriting earlier text", () => {
  const { prompt, heard, fire } = loadComposer();
  heard("hello");
  fire("beforeinput");
  heard("hello world", true);
  prompt.value = "hello world!";
  prompt.setSelectionRange(12, 12);
  fire("input");
  heard("next phrase", true);
  assert.equal(prompt.value, "hello world! next phrase");
});

test("dictating on an upper line of a scrolled-down prompt scrolls that line into view", () => {
  const lines = Array.from({ length: 20 }, (_, i) => `line ${i + 1}`).join("\n");
  const { prompt, heard, click } = loadComposer(lines);

  prompt.scrollTop = prompt.scrollHeight - prompt.clientHeight;
  click(6);
  heard("here", true);
  let caretBottom = 20;
  assert.ok(prompt.scrollTop <= caretBottom - 20, `expected scrollTop (${prompt.scrollTop}) <= ${caretBottom - 20}`);
  assert.ok(prompt.scrollTop >= caretBottom - prompt.clientHeight, `expected scrollTop (${prompt.scrollTop}) >= ${caretBottom - prompt.clientHeight}`);
  assert.equal(prompt.style.minHeight, "");

  prompt.scrollTop = prompt.scrollHeight - prompt.clientHeight;
  prompt.style.minHeight = "90px";
  click(prompt.value.indexOf("\nline 3"));
  heard("too", true);
  caretBottom = 40;
  assert.ok(prompt.scrollTop <= caretBottom - 20, `expected scrollTop (${prompt.scrollTop}) <= ${caretBottom - 20}`);
  assert.ok(prompt.scrollTop >= caretBottom - prompt.clientHeight, `expected scrollTop (${prompt.scrollTop}) >= ${caretBottom - prompt.clientHeight}`);
  assert.equal(prompt.style.minHeight, "90px");

  prompt.scrollTop = 0;
  click(prompt.value.indexOf("\nline 16"));
  heard("mid", true);
  caretBottom = 15 * 20;
  assert.ok(prompt.scrollTop <= caretBottom - 20, `expected scrollTop (${prompt.scrollTop}) <= ${caretBottom - 20}`);
  assert.ok(prompt.scrollTop >= caretBottom - prompt.clientHeight, `expected scrollTop (${prompt.scrollTop}) >= ${caretBottom - prompt.clientHeight}`);
});
