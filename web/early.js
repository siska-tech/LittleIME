
  // Runs before the engine is there. The browser owns the fields, so typing
  // works at once. A short, untouched ASCII draft is handed to the engine later.
  const early = window.early = { fields: new Map(), controller: new AbortController() };
  const signal = early.controller.signal;
  const form = window.demoForm = document.querySelector("form:not([hidden])");
  for (const field of form.querySelectorAll('[data-ime-mode="contextual"], [data-ime-mode="katakana"]')) {
    const state = { eligible: !field.value, composing: false, observed: "" };
    early.fields.set(field, state);
    field.addEventListener("compositionstart", () => { state.eligible = false; state.composing = true; }, { signal });
    field.addEventListener("compositionend", () => { state.composing = false; }, { signal });
    field.addEventListener("beforeinput", event => {
      if (!event.isTrusted || field.value !== state.observed) state.eligible = false;
    }, { signal });
    field.addEventListener("input", event => {
      if (field.value.length > 64 || event.isComposing ||
          !["insertText", "deleteContentBackward", "deleteContentForward"].includes(event.inputType)) state.eligible = false;
      state.observed = state.eligible ? field.value : "";
    }, { signal });
    field.addEventListener("keydown", event => {
      if (state.composing || event.isComposing || event.keyCode === 229) return;
      if (event.key === "Enter") state.eligible = false;
      if (event.key === " " && field.value && state.eligible && !event.ctrlKey && !event.altKey && !event.metaKey) event.preventDefault();
    }, { signal });
  }
  form.addEventListener("submit", event => event.preventDefault(), { signal });
