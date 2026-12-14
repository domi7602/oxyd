// CEF 158: Die WebUI setzt ihre Komponenten auch nach dem Laden neu zusammen.
(() => {
  if (location.protocol !== 'chrome:' || document.documentElement.hasAttribute('data-oxyd')) return;
  document.documentElement.setAttribute('data-oxyd', '');
  const logo = 'OXYD_LOGO';
  const seen = new WeakSet();

  // Nur feste UI-Beschriftungen ändern. Seiten-, Datei- und Erweiterungsnamen
  // sowie die Urheberhinweise und Links der Engine bleiben im Original.
  const labels = new Map([
    ['history-side-bar', '#history'],
    ['history-sync-promo', '#signed-out-description'],
    ['settings-section', '#title'],
    ['settings-menu', '#about-menu .menu-label, #people .menu-label'],
    ['settings-about-page', '.product-title'],
    ['settings-toggle-button', '#sub-label-text-with-link, .label, #sub-label'],
    ['settings-default-browser-page', '#makeDefaultLabel'],
    ['settings-safety-hub-module', '#subheader'],
    ['settings-privacy-guide-promo', '#bodyText'],
    ['settings-appearance-page', '.cr-padded-text'],
  ]);
  function brand(node) {
    const el = node.parentElement;
    const text = node.data;
    if (!el || !/Chromium|Chrome|Google und ich|^Version/.test(text)) return;
    const host = el.getRootNode().host?.localName;
    let next = text;
    if (el.matches('head > title') || (labels.has(host) && el.matches(labels.get(host)))) {
      next = text.replace(/\bChromium\b/g, 'Oxyd')
        .replace('Chrome-Steuerfelder', 'Oxyd-Steuerfelder')
        .replace(/\bin Chrome\b/g, 'in Oxyd')
        .replace('Google und ich', 'Profil und Dienste');
    } else if (host === 'settings-people-page' && el.id === 'profile-name' && text.trim() === 'Mein Chromium') {
      next = 'Mein Oxyd';
    } else if (host === 'settings-about-page' && el.matches('.secondary') && text.startsWith('Version')) {
      next = 'Engine-' + text;
    } else if (host === 'cr-link-row' && el.id === 'label' && el.getRootNode().host.id === 'help') {
      next = text.replace('Hilfe für Chromium aufrufen', 'Hilfe zur Browser-Engine');
    } else if (['extensions-sidebar', 'extensions-item-list'].includes(host) &&
               el.matches('a') && text.trim() === 'Chrome Web Store') {
      next = 'Web Store';
      el.title = 'Chrome Web Store (Google)';
    }
    if (next !== text) node.data = next;
  }

  function visit(node) {
    if (node.nodeType === Node.TEXT_NODE) return brand(node);
    if (node.nodeType === Node.ELEMENT_NODE) {
      if (node.matches('style, script, template, input, textarea, [contenteditable]')) return;
      if (node.matches('img#product-logo, img#productLogo')) {
        node.closest('picture')?.querySelectorAll('source').forEach(s => s.removeAttribute('srcset'));
        node.removeAttribute('srcset');
        node.src = logo;
        node.alt = 'Oxyd';
        if (node.id === 'productLogo') node.width = node.height = 40;
      } else if (node.matches('.info-sections') && node.getRootNode().host?.localName === 'settings-about-page'
                 && !node.closest('details')) {
        const details = document.createElement('details');
        const summary = document.createElement('summary');
        summary.textContent = 'Browser-Engine und Open-Source-Lizenzen';
        summary.style.cssText = 'cursor:pointer;padding:16px 20px';
        node.before(details);
        details.append(summary, node);
      } else if (node.matches('#about-menu cr-icon, #web-store-icon') && !node.hidden) {
        node.hidden = true;
        node.style.display = 'none';
        const icon = document.createElement('img');
        icon.src = logo;
        icon.alt = '';
        icon.width = icon.height = 20;
        icon.style.marginInlineEnd = '20px';
        node.before(icon);
      }
      if (node.shadowRoot) watch(node.shadowRoot);
    }
    for (const child of [...node.childNodes]) visit(child);
  }

  const observer = new MutationObserver(records => {
    for (const record of records) {
      if (record.type === 'characterData') brand(record.target);
      else record.addedNodes.forEach(visit);
    }
  });
  function watch(root) {
    if (seen.has(root)) return;
    seen.add(root);
    visit(root);
    observer.observe(root, {childList:true, subtree:true, characterData:true});
  }
  watch(document);
})();
