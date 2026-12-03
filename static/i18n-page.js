(function () {
  const languageIdPattern = /^[a-z]{2,3}(?:-[A-Za-z0-9]{2,8})*$/;
  const attributes = ["placeholder", "title", "aria-label", "alt"];
  let language = "de";
  let languageRequest = 0;
  let translations = {};

  function detectBrowserLanguage(supported) {
    const preferences = typeof navigator !== "undefined"
      ? [...(navigator.languages || []), navigator.language]
      : [];
    for (const preference of preferences) {
      if (typeof preference !== "string") continue;
      const normalized = preference.toLowerCase();
      const match = supported.find((id) => id.toLowerCase() === normalized) ||
        supported.find((id) => id.toLowerCase() === normalized.split("-")[0]);
      if (match) return match;
    }
    return supported.includes("de") ? "de" : supported[0] || "de";
  }

  function translate(value) {
    const text = String(value);
    const trimmed = text.trim();
    if (!trimmed) return text;
    let translated = translations[trimmed];
    if (!translated && trimmed.startsWith("tap — ")) {
      const suffix = translations[trimmed.slice(6)];
      if (suffix) translated = "tap — " + suffix;
    }
    if (!translated && trimmed.startsWith("Сегодня, ")) {
      translated = "Heute, " + trimmed.slice(9);
    }
    if (!translated) return text;
    return text.slice(0, text.indexOf(trimmed)) + translated + text.slice(text.indexOf(trimmed) + trimmed.length);
  }

  function applyTranslations() {
    document.documentElement.lang = language;
    const title = document.title;
    const originalTitle = document.documentElement.dataset.i18nOriginalTitle || title;
    document.documentElement.dataset.i18nOriginalTitle = originalTitle;
    document.title = translate(originalTitle);

    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT, {
      acceptNode(node) {
        return node.parentElement && node.parentElement.closest("script, style") ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT;
      },
    });
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const current = node.nodeValue || "";
      const original = node.__tapI18nOriginal || current;
      node.__tapI18nOriginal = original;
      const translated = translate(original);
      if (current !== translated) node.nodeValue = translated;
    }

    document.body.querySelectorAll("input, textarea, button, [title], [aria-label], img").forEach((element) => {
      attributes.forEach((attribute) => {
        if (!element.hasAttribute(attribute)) return;
        const key = "tapI18nOriginal" + attribute.replace(/(^|-)([a-z])/g, (_, __, letter) => letter.toUpperCase());
        const original = element.dataset[key] || element.getAttribute(attribute) || "";
        element.dataset[key] = original;
        const translated = translate(original);
        if (element.getAttribute(attribute) !== translated) element.setAttribute(attribute, translated);
      });
    });
  }

  async function loadLanguage(nextLanguage) {
    const requestId = ++languageRequest;
    language = nextLanguage;
    try {
      localStorage.setItem("tap:language", language);
    } catch (error) {
      console.warn("Could not save language preference:", error);
    }
    document.querySelectorAll('form[action="/"], form[action="/resend"]').forEach((form) => {
      let input = form.querySelector('input[name="language"]');
      if (!input) {
        input = document.createElement("input");
        input.type = "hidden";
        input.name = "language";
        form.appendChild(input);
      }
      input.value = language;
    });
    const response = await fetch("/static/i18n/" + encodeURIComponent(language) + ".json");
    if (!response.ok) throw new Error("Could not load " + language + " translations (" + response.status + ")");
    const dictionary = await response.json();
    if (!dictionary || Array.isArray(dictionary) || typeof dictionary !== "object") {
      throw new Error("Translation file must contain a JSON object");
    }
    for (const [key, value] of Object.entries(dictionary)) {
      if (typeof value !== "string") throw new Error("Translation for \"" + key + "\" must be a string");
    }
    if (requestId !== languageRequest) return;
    translations = dictionary;
    applyTranslations();
  }

  async function initialize() {
    const response = await fetch("/static/i18n/languages.json");
    if (!response.ok) throw new Error("Could not load language catalog (" + response.status + ")");
    const catalog = await response.json();
    if (!Array.isArray(catalog)) throw new Error("Language catalog must be an array");
    const supported = catalog.filter((entry) =>
      entry &&
      typeof entry.id === "string" &&
      languageIdPattern.test(entry.id) &&
      typeof entry.label === "string"
    );
    if (!supported.some((entry) => entry.id === "ru") || !supported.some((entry) => entry.id === "de")) {
      throw new Error("Language catalog must include Russian and German");
    }

    const selector = document.createElement("select");
    selector.className = "tap-locale-select";
    selector.setAttribute("aria-label", "Язык интерфейса");
    selector.title = "Язык интерфейса";
    selector.style.cssText = "position:fixed;z-index:10000;top:14px;right:14px;padding:8px 10px;border:1px solid #999;border-radius:8px;background:#fff;color:#222;font:600 13px system-ui;cursor:pointer";
    supported.forEach((entry) => {
      const option = document.createElement("option");
      option.value = entry.id;
      option.textContent = entry.label;
      selector.appendChild(option);
    });
    document.body.appendChild(selector);

    let savedLanguage;
    try {
      savedLanguage = localStorage.getItem("tap:language");
    } catch (error) {
      console.warn("Could not read language preference:", error);
    }
    const supportedIds = supported.map((entry) => entry.id);
    language = supportedIds.includes(savedLanguage)
      ? savedLanguage
      : detectBrowserLanguage(supportedIds);
    selector.value = language;
    selector.addEventListener("change", () => {
      loadLanguage(selector.value).catch((error) => console.error("Translation file error:", error));
    });
    await loadLanguage(language);

    const observer = new MutationObserver(applyTranslations);
    observer.observe(document.body, {
      childList: true,
      subtree: true,
      characterData: true,
      attributes: true,
      attributeFilter: attributes,
    });
  }

  initialize().catch((error) => console.error("Page localization error:", error));
})();
