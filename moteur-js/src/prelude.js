// Prélude du moteur JavaScript de R OS : DOM, événements, minuteurs et
// environnement « window », construits sur les primitives natives __dom.
// Vie privée : pas de cookies, stockage en mémoire seulement, aucun accès
// réseau (fetch / XMLHttpRequest refusés), agent utilisateur générique.
(function () {
  "use strict";
  const D = __dom;
  const G = globalThis;
  const cache = new Map();
  const ecouteurs = new Map(); // clé (id de nœud ou "window") → { type: [ { f, une } ] }
  const proprietes = new Map(); // clé → { type: fonction } (el.onclick = …)
  const compiles = new Map(); // attributs onclick compilés

  // ---------------------------------------------------------------- nœuds
  function nd(id) {
    if (id === undefined || id === null || id < 0) return null;
    let o = cache.get(id);
    if (o) return o;
    const t = D.type(id);
    let proto = ElementProto;
    if (t === 3) proto = TexteProto;
    else if (t === 9) proto = DocumentProto;
    else if (t === 11) proto = FragmentProto;
    o = Object.create(proto);
    Object.defineProperty(o, "__id", { value: id });
    cache.set(id, o);
    return o;
  }
  function liste(ids) {
    const a = ids.map(nd);
    a.item = (i) => a[i] || null;
    return a;
  }
  function idDe(x) {
    if (x && typeof x === "object" && "__id" in x) return x.__id;
    return D.creerTexte(String(x));
  }
  function freres(o) {
    const p = D.parent(o.__id);
    return p < 0 ? [o.__id] : D.enfants(p);
  }
  function estElement(id) {
    return D.type(id) === 1;
  }
  const camel = (s) => s.replace(/-([a-z])/g, (_, c) => c.toUpperCase());
  const kebab = (s) => s.replace(/[A-Z]/g, (c) => "-" + c.toLowerCase());

  const NoeudProto = {
    get nodeType() { return D.type(this.__id); },
    get nodeName() {
      const t = D.type(this.__id);
      return t === 3 ? "#text" : t === 9 ? "#document" : t === 11 ? "#document-fragment" : D.balise(this.__id).toUpperCase();
    },
    get ownerDocument() { return document; },
    get parentNode() { return nd(D.parent(this.__id)); },
    get parentElement() {
      const p = D.parent(this.__id);
      return p > 0 && estElement(p) ? nd(p) : null;
    },
    get childNodes() { return liste(D.enfants(this.__id)); },
    get children() { return liste(D.enfants(this.__id).filter(estElement)); },
    get childElementCount() { return D.enfants(this.__id).filter(estElement).length; },
    get firstChild() { const e = D.enfants(this.__id); return nd(e.length ? e[0] : -1); },
    get lastChild() { const e = D.enfants(this.__id); return nd(e.length ? e[e.length - 1] : -1); },
    get firstElementChild() { const e = D.enfants(this.__id).filter(estElement); return nd(e.length ? e[0] : -1); },
    get lastElementChild() { const e = D.enfants(this.__id).filter(estElement); return nd(e.length ? e[e.length - 1] : -1); },
    get nextSibling() { const f = freres(this), i = f.indexOf(this.__id); return nd(i >= 0 && i + 1 < f.length ? f[i + 1] : -1); },
    get previousSibling() { const f = freres(this), i = f.indexOf(this.__id); return nd(i > 0 ? f[i - 1] : -1); },
    get nextElementSibling() { const f = freres(this).filter(estElement), i = f.indexOf(this.__id); return nd(i >= 0 && i + 1 < f.length ? f[i + 1] : -1); },
    get previousElementSibling() { const f = freres(this).filter(estElement), i = f.indexOf(this.__id); return nd(i > 0 ? f[i - 1] : -1); },
    get isConnected() { return D.connecte(this.__id); },
    get textContent() { return D.texte(this.__id); },
    set textContent(v) { D.poserTexte(this.__id, v === null || v === undefined ? "" : String(v)); },
    get innerText() { return D.texte(this.__id); },
    set innerText(v) { D.poserTexte(this.__id, v === null || v === undefined ? "" : String(v)); },
    get nodeValue() { return D.type(this.__id) === 3 ? D.texte(this.__id) : null; },
    set nodeValue(v) { if (D.type(this.__id) === 3) D.poserTexte(this.__id, String(v)); },
    hasChildNodes() { return D.enfants(this.__id).length > 0; },
    appendChild(c) { D.inserer(this.__id, idDe(c), -1); return c; },
    insertBefore(c, ref) { D.inserer(this.__id, idDe(c), ref ? ref.__id : -1); return c; },
    removeChild(c) { D.retirer(c.__id); return c; },
    replaceChild(n, o) { this.insertBefore(n, o); D.retirer(o.__id); return o; },
    remove() { D.retirer(this.__id); },
    append(...xs) { for (const x of xs) D.inserer(this.__id, idDe(x), -1); },
    prepend(...xs) { const p = this.firstChild; for (const x of xs) D.inserer(this.__id, idDe(x), p ? p.__id : -1); },
    before(...xs) { const p = D.parent(this.__id); if (p >= 0) for (const x of xs) D.inserer(p, idDe(x), this.__id); },
    after(...xs) {
      const p = D.parent(this.__id);
      if (p < 0) return;
      const n = this.nextSibling;
      for (const x of xs) D.inserer(p, idDe(x), n ? n.__id : -1);
    },
    replaceWith(...xs) { this.before(...xs); D.retirer(this.__id); },
    replaceChildren(...xs) { for (const c of D.enfants(this.__id)) D.retirer(c); this.append(...xs); },
    cloneNode(profond) { return nd(D.cloner(this.__id, !!profond)); },
    contains(o) {
      if (!o) return false;
      let x = o.__id;
      while (x >= 0) { if (x === this.__id) return true; x = D.parent(x); }
      return false;
    },
    getRootNode() { return document; },
    isSameNode(o) { return o === this; },
    isEqualNode(o) { return !!o && o.outerHTML === this.outerHTML; },
    compareDocumentPosition() { return 0; },
    addEventListener(type, f, opts) { ajouterEcouteur(this.__id, type, f, opts); },
    removeEventListener(type, f) { retirerEcouteur(this.__id, type, f); },
    dispatchEvent(ev) { return !envoyer(this.__id, ev); },
    normalize() {},
  };

  // propriétés onclick, onchange…
  const EVENEMENTS = ["click", "dblclick", "mousedown", "mouseup", "mouseover", "mouseout", "mouseenter", "mouseleave", "change", "input", "submit",
    "keydown", "keyup", "keypress", "focus", "blur", "load", "error", "scroll", "resize", "touchstart", "touchend", "pointerdown", "pointerup"];
  function proprietesEvenements(proto, cle) {
    for (const t of EVENEMENTS) {
      Object.defineProperty(proto, "on" + t, {
        get() { const m = proprietes.get(cle ? cle : this.__id); return (m && m[t]) || null; },
        set(f) {
          const k = cle ? cle : this.__id;
          let m = proprietes.get(k);
          if (!m) proprietes.set(k, (m = {}));
          m[t] = typeof f === "function" ? f : null;
        },
        configurable: true,
      });
    }
  }
  proprietesEvenements(NoeudProto, null);

  const TexteProto = Object.create(NoeudProto, {
    data: { get() { return D.texte(this.__id); }, set(v) { D.poserTexte(this.__id, String(v)); } },
    length: { get() { return D.texte(this.__id).length; } },
    wholeText: { get() { return D.texte(this.__id); } },
  });

  function selection(id, sel, tous) { return D.selection(id, String(sel), tous); }
  const RequetesProto = {
    querySelector(s) { const r = selection(this.__id, s, false); return nd(r.length ? r[0] : -1); },
    querySelectorAll(s) { return liste(selection(this.__id, s, true)); },
    getElementsByTagName(t) { return liste(t === "*" ? selection(this.__id, "*", true) : selection(this.__id, t, true)); },
    getElementsByClassName(c) {
      const s = String(c).trim().split(/\s+/).filter((x) => x).map((x) => "." + x.replace(/([^\w-])/g, "\\$1")).join("");
      return liste(s ? selection(this.__id, s, true) : []);
    },
    getElementsByName(n) { return liste(selection(this.__id, '[name="' + String(n).replace(/"/g, '\\"') + '"]', true)); },
  };

  const FragmentProto = Object.create(NoeudProto);
  Object.assign(FragmentProto, RequetesProto);
  FragmentProto.getElementById = function (i) { return this.querySelector("#" + String(i).replace(/([^\w-])/g, "\\$1")); };

  // style : Proxy relié à l'attribut style=""
  function lireStyle(id) {
    const m = new Map();
    const s = D.attr(id, "style");
    if (s) for (const d of s.split(";")) {
      const i = d.indexOf(":");
      if (i > 0) m.set(d.slice(0, i).trim().toLowerCase(), d.slice(i + 1).trim());
    }
    return m;
  }
  function ecrireStyle(id, m) {
    const t = [];
    for (const [k, v] of m) if (v !== "" && v !== null && v !== undefined) t.push(k + ": " + v);
    if (t.length) D.poserAttr(id, "style", t.join("; ")); else D.retirerAttr(id, "style");
  }
  const styles = new Map();
  function style(id) {
    let p = styles.get(id);
    if (p) return p;
    const cible = {
      setProperty(k, v) { const m = lireStyle(id); m.set(String(k).toLowerCase(), String(v)); ecrireStyle(id, m); },
      getPropertyValue(k) { return lireStyle(id).get(String(k).toLowerCase()) || ""; },
      removeProperty(k) { const m = lireStyle(id); const v = m.get(k) || ""; m.delete(String(k).toLowerCase()); ecrireStyle(id, m); return v; },
    };
    p = new Proxy(cible, {
      get(t, k) {
        if (typeof k !== "string") return undefined;
        if (k in t) return t[k];
        if (k === "cssText") return D.attr(id, "style") || "";
        if (k === "length") return lireStyle(id).size;
        return lireStyle(id).get(kebab(k)) || "";
      },
      set(t, k, v) {
        if (typeof k !== "string") return true;
        if (k === "cssText") { D.poserAttr(id, "style", String(v)); return true; }
        const m = lireStyle(id);
        m.set(kebab(k), v === null || v === undefined ? "" : String(v));
        ecrireStyle(id, m);
        return true;
      },
    });
    styles.set(id, p);
    return p;
  }
  function dataset(id) {
    return new Proxy({}, {
      get(_, k) { if (typeof k !== "string") return undefined; const v = D.attr(id, "data-" + kebab(k)); return v === null ? undefined : v; },
      set(_, k, v) { D.poserAttr(id, "data-" + kebab(String(k)), String(v)); return true; },
      deleteProperty(_, k) { D.retirerAttr(id, "data-" + kebab(String(k))); return true; },
      has(_, k) { return D.attr(id, "data-" + kebab(String(k))) !== null; },
      ownKeys() { return D.nomsAttrs(id).filter((n) => n.startsWith("data-")).map((n) => camel(n.slice(5))); },
      getOwnPropertyDescriptor(_, k) { const v = D.attr(id, "data-" + kebab(String(k))); return v === null ? undefined : { value: v, enumerable: true, configurable: true }; },
    });
  }
  function classes(id) {
    const lire = () => (D.attr(id, "class") || "").split(/\s+/).filter((x) => x);
    const ecrire = (l) => D.poserAttr(id, "class", l.join(" "));
    return {
      add(...c) { const l = lire(); for (const x of c) if (!l.includes(x)) l.push(x); ecrire(l); },
      remove(...c) { ecrire(lire().filter((x) => !c.includes(x))); },
      toggle(c, force) {
        const l = lire(), a = l.includes(c);
        const v = force === undefined ? !a : !!force;
        if (v && !a) l.push(c);
        ecrire(v ? l : l.filter((x) => x !== c));
        return v;
      },
      contains(c) { return lire().includes(c); },
      replace(a, b) { const l = lire(), i = l.indexOf(a); if (i < 0) return false; l[i] = b; ecrire(l); return true; },
      item(i) { return lire()[i] || null; },
      get length() { return lire().length; },
      get value() { return D.attr(id, "class") || ""; },
      toString() { return D.attr(id, "class") || ""; },
      forEach(f) { lire().forEach(f); },
      [Symbol.iterator]() { return lire()[Symbol.iterator](); },
    };
  }

  const ElementProto = Object.create(NoeudProto);
  Object.assign(ElementProto, RequetesProto);
  Object.defineProperties(ElementProto, Object.getOwnPropertyDescriptors({
    get tagName() { return D.balise(this.__id).toUpperCase(); },
    get localName() { return D.balise(this.__id); },
    get id() { return D.attr(this.__id, "id") || ""; },
    set id(v) { D.poserAttr(this.__id, "id", String(v)); },
    get className() { return D.attr(this.__id, "class") || ""; },
    set className(v) { D.poserAttr(this.__id, "class", String(v)); },
    get classList() { return classes(this.__id); },
    get style() { return style(this.__id); },
    get dataset() { return dataset(this.__id); },
    get attributes() {
      const a = D.nomsAttrs(this.__id).map((n) => ({ name: n, value: D.attr(this.__id, n), nodeName: n, nodeValue: D.attr(this.__id, n) }));
      a.getNamedItem = (n) => a.find((x) => x.name === n) || null;
      a.item = (i) => a[i] || null;
      return a;
    },
    getAttribute(k) { return D.attr(this.__id, String(k)); },
    setAttribute(k, v) { D.poserAttr(this.__id, String(k), String(v)); },
    removeAttribute(k) { D.retirerAttr(this.__id, String(k)); },
    hasAttribute(k) { return D.attr(this.__id, String(k)) !== null; },
    hasAttributes() { return D.nomsAttrs(this.__id).length > 0; },
    toggleAttribute(k, force) {
      const a = this.hasAttribute(k);
      const v = force === undefined ? !a : !!force;
      if (v) D.poserAttr(this.__id, k, ""); else D.retirerAttr(this.__id, k);
      return v;
    },
    getAttributeNames() { return D.nomsAttrs(this.__id); },
    getAttributeNS(_, k) { return this.getAttribute(k); },
    setAttributeNS(_, k, v) { this.setAttribute(k, v); },
    get innerHTML() { return D.serialiser(this.__id, true); },
    set innerHTML(h) {
      for (const c of D.enfants(this.__id)) D.retirer(c);
      for (const r of D.analyser(String(h))) D.inserer(this.__id, r, -1);
    },
    get outerHTML() { return D.serialiser(this.__id, false); },
    set outerHTML(h) {
      const p = D.parent(this.__id);
      if (p < 0) return;
      for (const r of D.analyser(String(h))) D.inserer(p, r, this.__id);
      D.retirer(this.__id);
    },
    insertAdjacentHTML(pos, h) {
      const ids = D.analyser(String(h));
      const p = D.parent(this.__id);
      const n = this.nextSibling, f = this.firstChild;
      switch (String(pos).toLowerCase()) {
        case "beforebegin": if (p >= 0) for (const r of ids) D.inserer(p, r, this.__id); break;
        case "afterbegin": for (const r of ids) D.inserer(this.__id, r, f ? f.__id : -1); break;
        case "beforeend": for (const r of ids) D.inserer(this.__id, r, -1); break;
        case "afterend": if (p >= 0) for (const r of ids) D.inserer(p, r, n ? n.__id : -1); break;
      }
    },
    insertAdjacentElement(pos, el) {
      const p = D.parent(this.__id);
      switch (String(pos).toLowerCase()) {
        case "beforebegin": if (p >= 0) D.inserer(p, el.__id, this.__id); break;
        case "afterbegin": { const f = this.firstChild; D.inserer(this.__id, el.__id, f ? f.__id : -1); break; }
        case "beforeend": D.inserer(this.__id, el.__id, -1); break;
        case "afterend": { const n = this.nextSibling; if (p >= 0) D.inserer(p, el.__id, n ? n.__id : -1); break; }
      }
      return el;
    },
    insertAdjacentText(pos, t) { this.insertAdjacentElement(pos, document.createTextNode(t)); },
    matches(s) { return D.correspond(this.__id, String(s)); },
    webkitMatchesSelector(s) { return D.correspond(this.__id, String(s)); },
    closest(s) {
      let x = this.__id;
      while (x > 0) { if (estElement(x) && D.correspond(x, String(s))) return nd(x); x = D.parent(x); }
      return null;
    },
    click() { envoyer(this.__id, new MouseEvent("click", { bubbles: true, cancelable: true })); },
    focus() { document.activeElement = this; },
    blur() {},
    scrollIntoView() {},
    scrollTo() {},
    scrollBy() {},
    animate() { return { finished: Promise.resolve(), cancel() {}, play() {}, pause() {}, onfinish: null }; },
    getAnimations() { return []; },
    attachShadow() { return this; },
    requestFullscreen() { return Promise.reject(new Error("refusé")); },
    getBoundingClientRect() { return { x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0, toJSON() { return this; } }; },
    getClientRects() { return []; },
    get offsetWidth() { return 0; }, get offsetHeight() { return 0; }, get offsetTop() { return 0; }, get offsetLeft() { return 0; },
    get offsetParent() { return null; },
    get clientWidth() { return 0; }, get clientHeight() { return 0; },
    get scrollWidth() { return 0; }, get scrollHeight() { return 0; },
    scrollTop: 0, scrollLeft: 0,
    get value() {
      const b = D.balise(this.__id);
      if (b === "textarea") return D.texte(this.__id);
      if (b === "select") { const o = this.querySelector("option[selected]") || this.querySelector("option"); return o ? o.value : ""; }
      const v = D.attr(this.__id, "value");
      return v === null ? (b === "option" ? D.texte(this.__id) : "") : v;
    },
    set value(v) {
      if (D.balise(this.__id) === "textarea") D.poserTexte(this.__id, String(v));
      else D.poserAttr(this.__id, "value", String(v));
    },
    get checked() { return D.attr(this.__id, "checked") !== null; },
    set checked(v) { if (v) D.poserAttr(this.__id, "checked", ""); else D.retirerAttr(this.__id, "checked"); },
    get selected() { return D.attr(this.__id, "selected") !== null; },
    set selected(v) { if (v) D.poserAttr(this.__id, "selected", ""); else D.retirerAttr(this.__id, "selected"); },
    get disabled() { return D.attr(this.__id, "disabled") !== null; },
    set disabled(v) { if (v) D.poserAttr(this.__id, "disabled", ""); else D.retirerAttr(this.__id, "disabled"); },
    get hidden() { return D.attr(this.__id, "hidden") !== null; },
    set hidden(v) { if (v) D.poserAttr(this.__id, "hidden", ""); else D.retirerAttr(this.__id, "hidden"); },
    get open() { return D.attr(this.__id, "open") !== null; },
    set open(v) { if (v) D.poserAttr(this.__id, "open", ""); else D.retirerAttr(this.__id, "open"); },
    get options() { return this.querySelectorAll("option"); },
    get selectedIndex() { return this.querySelectorAll("option").findIndex((o) => o.selected); },
    get form() { return this.closest("form"); },
    get elements() { return this.querySelectorAll("input,select,textarea,button"); },
    submit() {}, reset() {},
    get content() { return this; },
  }));
  for (const a of ["href", "src", "type", "name", "placeholder", "alt", "title", "lang", "dir", "rel", "target", "action", "method", "for", "role", "width", "height", "min", "max", "step", "pattern", "label"]) {
    const p = a === "for" ? "htmlFor" : a;
    Object.defineProperty(ElementProto, p, {
      get() { const v = D.attr(this.__id, a); return v === null ? "" : v; },
      set(v) { D.poserAttr(this.__id, a, String(v)); },
      configurable: true,
    });
  }

  // ---------------------------------------------------------------- événements
  class Event {
    constructor(type, init) {
      init = init || {};
      this.type = String(type);
      this.bubbles = !!init.bubbles;
      this.cancelable = !!init.cancelable;
      this.composed = !!init.composed;
      this.defaultPrevented = false;
      this.target = null;
      this.currentTarget = null;
      this.eventPhase = 0;
      this.isTrusted = false;
      this.timeStamp = horloge;
      this._arret = false;
      this._arretImmediat = false;
    }
    preventDefault() { if (this.cancelable) this.defaultPrevented = true; }
    stopPropagation() { this._arret = true; }
    stopImmediatePropagation() { this._arret = true; this._arretImmediat = true; }
    composedPath() { return []; }
    get srcElement() { return this.target; }
    get returnValue() { return !this.defaultPrevented; }
    set returnValue(v) { if (!v) this.preventDefault(); }
    initEvent(t, b, c) { this.type = t; this.bubbles = !!b; this.cancelable = !!c; }
  }
  class UIEvent extends Event { constructor(t, i) { super(t, i); this.detail = (i && i.detail) || 0; this.view = G; } }
  class MouseEvent extends UIEvent {
    constructor(t, i) {
      super(t, i);
      i = i || {};
      this.button = i.button || 0; this.buttons = i.buttons || 0;
      this.clientX = i.clientX || 0; this.clientY = i.clientY || 0;
      this.pageX = this.clientX; this.pageY = this.clientY; this.screenX = 0; this.screenY = 0;
      this.offsetX = 0; this.offsetY = 0;
      this.altKey = !!i.altKey; this.ctrlKey = !!i.ctrlKey; this.shiftKey = !!i.shiftKey; this.metaKey = !!i.metaKey;
      this.relatedTarget = i.relatedTarget || null;
    }
  }
  class KeyboardEvent extends UIEvent {
    constructor(t, i) { super(t, i); i = i || {}; this.key = i.key || ""; this.code = i.code || ""; this.keyCode = i.keyCode || 0; this.which = this.keyCode; this.repeat = false;
      this.altKey = !!i.altKey; this.ctrlKey = !!i.ctrlKey; this.shiftKey = !!i.shiftKey; this.metaKey = !!i.metaKey; }
  }
  class CustomEvent extends Event { constructor(t, i) { super(t, i); this.detail = i && i.detail !== undefined ? i.detail : null; } }
  class EventTarget {
    constructor() { this.__cle = "objet" + ++seqCle; }
    addEventListener(t, f, o) { ajouterEcouteur(this.__cle, t, f, o); }
    removeEventListener(t, f) { retirerEcouteur(this.__cle, t, f); }
    dispatchEvent(ev) { ev.target = this; appeler(this.__cle, this, ev); return !ev.defaultPrevented; }
  }
  let seqCle = 0;

  function ajouterEcouteur(cle, type, f, opts) {
    if (!f) return;
    let m = ecouteurs.get(cle);
    if (!m) ecouteurs.set(cle, (m = {}));
    const l = m[type] || (m[type] = []);
    if (l.some((e) => e.f === f)) return;
    l.push({ f, une: !!(opts && typeof opts === "object" && opts.once) });
  }
  function retirerEcouteur(cle, type, f) {
    const m = ecouteurs.get(cle);
    if (m && m[type]) m[type] = m[type].filter((e) => e.f !== f);
  }
  function rapporter(e) {
    try { D.journal("[erreur] " + (e && e.stack ? e.stack : String(e))); } catch (_) {}
  }
  function gestionnaireAttribut(id, type) {
    if (typeof id !== "number") return null;
    const code = D.type(id) === 1 ? D.attr(id, "on" + type) : null;
    if (!code) return null;
    const k = id + ":" + type + ":" + code;
    let f = compiles.get(k);
    if (f === undefined) {
      try { f = new Function("event", code); } catch (e) { rapporter(e); f = null; }
      compiles.set(k, f);
    }
    return f;
  }
  function appeler(cle, cible, ev) {
    ev.currentTarget = cible;
    const m = ecouteurs.get(cle);
    if (m && m[ev.type]) {
      for (const e of m[ev.type].slice()) {
        if (e.une) retirerEcouteur(cle, ev.type, e.f);
        try {
          const r = typeof e.f === "function" ? e.f.call(cible, ev) : e.f.handleEvent(ev);
          if (r === false) ev.preventDefault();
        } catch (x) { rapporter(x); }
        if (ev._arretImmediat) return;
      }
    }
    const p = proprietes.get(cle);
    const f = (p && p[ev.type]) || gestionnaireAttribut(cle, ev.type);
    if (f) {
      try { if (f.call(cible, ev) === false) ev.preventDefault(); } catch (x) { rapporter(x); }
    }
  }
  /// Envoie `ev` au nœud `id` puis le fait remonter ; renvoie vrai si empêché.
  function envoyer(id, ev) {
    ev.target = nd(id);
    const chemin = [];
    let x = id;
    while (x >= 0) { chemin.push(x); if (x === 0) break; x = D.parent(x); }
    for (let i = 0; i < chemin.length; i++) {
      appeler(chemin[i], nd(chemin[i]), ev);
      if (ev._arret || !ev.bubbles) break;
    }
    if (ev.bubbles && !ev._arret && chemin[chemin.length - 1] === 0) appeler("window", G, ev);
    return ev.defaultPrevented;
  }

  // ---------------------------------------------------------------- document
  const DocumentProto = Object.create(NoeudProto);
  Object.assign(DocumentProto, RequetesProto);
  let etatDocument = "loading";
  Object.defineProperties(DocumentProto, Object.getOwnPropertyDescriptors({
    getElementById(i) { return nd(D.parId(String(i))); },
    createElement(t) { return nd(D.creer(String(t))); },
    createElementNS(_, t) { return nd(D.creer(String(t))); },
    createTextNode(t) { return nd(D.creerTexte(String(t))); },
    createComment() { return nd(D.creerTexte("")); },
    createDocumentFragment() { return nd(D.creer("#fragment")); },
    createEvent() { return new Event(""); },
    createRange() { return { selectNodeContents() {}, setStart() {}, setEnd() {}, collapse() {}, createContextualFragment(h) { const f = document.createDocumentFragment(); for (const r of D.analyser(String(h))) D.inserer(f.__id, r, -1); return f; }, getBoundingClientRect() { return { top: 0, left: 0, width: 0, height: 0 }; } }; },
    importNode(n, p) { return n.cloneNode(p); },
    adoptNode(n) { return n; },
    get documentElement() { return this.querySelector("html"); },
    get head() { return this.querySelector("head"); },
    get body() { return this.querySelector("body"); },
    get title() { const t = this.querySelector("title"); return t ? t.textContent.trim() : ""; },
    set title(v) { let t = this.querySelector("title"); if (t) t.textContent = String(v); },
    get cookie() { return ""; },
    set cookie(_) {},
    get readyState() { return etatDocument; },
    get location() { return G.location; },
    set location(v) { G.location.href = String(v); },
    get URL() { return D.url; },
    get documentURI() { return D.url; },
    get domain() { return G.location.hostname; },
    get referrer() { return ""; },
    get defaultView() { return G; },
    get visibilityState() { return "visible"; },
    get hidden() { return false; },
    get compatMode() { return "CSS1Compat"; },
    get characterSet() { return "UTF-8"; },
    get currentScript() { return null; },
    get forms() { return this.querySelectorAll("form"); },
    get images() { return this.querySelectorAll("img"); },
    get links() { return this.querySelectorAll("a[href]"); },
    get scripts() { return this.querySelectorAll("script"); },
    get fonts() { return { ready: Promise.resolve(), add() {}, check() { return true; }, load() { return Promise.resolve([]); } }; },
    hasFocus() { return true; },
    write(h) { const b = this.body || this.documentElement; if (b) for (const r of D.analyser(String(h))) D.inserer(b.__id, r, -1); },
    writeln(h) { this.write(String(h) + "\n"); },
    open() {}, close() {},
    execCommand() { return false; },
    getSelection() { return G.getSelection(); },
    elementFromPoint() { return null; },
    get implementation() {
      return {
        hasFeature() { return true; },
        createHTMLDocument(titre) {
          const html = D.creer("html"), head = D.creer("head"), body = D.creer("body");
          D.inserer(html, head, -1);
          D.inserer(html, body, -1);
          if (titre !== undefined) { const t = D.creer("title"); D.inserer(t, D.creerTexte(String(titre)), -1); D.inserer(head, t, -1); }
          const doc = Object.create(document);
          Object.defineProperties(doc, {
            documentElement: { get() { return nd(html); } },
            head: { get() { return nd(head); } },
            body: { get() { return nd(body); } },
            querySelector: { value: (s) => nd(html).querySelector(s) || (nd(html).matches(s) ? nd(html) : null) },
            querySelectorAll: { value: (s) => nd(html).querySelectorAll(s) },
            getElementById: { value: (i) => nd(html).querySelector("#" + String(i).replace(/([^\w-])/g, "\\$1")) },
            getElementsByTagName: { value: (t) => nd(html).getElementsByTagName(t) },
          });
          return doc;
        },
        createDocument() { return this.createHTMLDocument(""); },
      };
    },
    activeElement: null,
  }));
  const document = nd(0);

  // ---------------------------------------------------------------- minuteurs
  let horloge = 0;
  let minuteurs = [];
  let seq = 1;
  function programmer(f, d, args, rep) {
    const id = seq++;
    const delai = Math.max(0, Number(d) || 0);
    minuteurs.push({ id, t: horloge + delai, f, args, rep: rep ? Math.max(delai, 10) : 0 });
    return id;
  }
  G.setTimeout = (f, d, ...a) => programmer(f, d, a, false);
  G.setInterval = (f, d, ...a) => programmer(f, d, a, true);
  G.clearTimeout = G.clearInterval = (id) => { minuteurs = minuteurs.filter((m) => m.id !== id); };
  G.requestAnimationFrame = (f) => programmer(() => f(horloge), 16, [], false);
  G.cancelAnimationFrame = G.clearTimeout;
  G.requestIdleCallback = (f) => programmer(() => f({ didTimeout: false, timeRemaining: () => 10 }), 1, [], false);
  G.cancelIdleCallback = G.clearTimeout;
  G.queueMicrotask = (f) => { Promise.resolve().then(f); };
  G.__ros_minuteurs = function (budget) {
    const fin = horloge + budget;
    let n = 0;
    while (n < 2000) {
      let k = -1;
      for (let i = 0; i < minuteurs.length; i++) if (minuteurs[i].t <= fin && (k < 0 || minuteurs[i].t < minuteurs[k].t)) k = i;
      if (k < 0) break;
      const m = minuteurs[k];
      minuteurs.splice(k, 1);
      horloge = Math.max(horloge, m.t);
      if (m.rep) minuteurs.push({ id: m.id, t: m.t + m.rep, f: m.f, args: m.args, rep: m.rep });
      try { typeof m.f === "function" ? m.f(...m.args) : (0, eval)(String(m.f)); } catch (e) { rapporter(e); }
      n++;
    }
    horloge = fin;
  };

  // ---------------------------------------------------------------- window
  const u = (() => {
    const m = /^(\w+:)\/\/([^\/?#:]*)(:\d+)?([^?#]*)(\?[^#]*)?(#.*)?$/.exec(D.url) || [];
    return { protocol: m[1] || "https:", hostname: m[2] || "", port: m[3] ? m[3].slice(1) : "", pathname: m[4] || "/", search: m[5] || "", hash: m[6] || "" };
  })();
  G.location = {
    href: D.url, protocol: u.protocol, hostname: u.hostname, port: u.port, host: u.hostname + (u.port ? ":" + u.port : ""),
    pathname: u.pathname, search: u.search, hash: u.hash, origin: u.protocol + "//" + u.hostname + (u.port ? ":" + u.port : ""),
    assign() {}, replace() {}, reload() {}, toString() { return D.url; },
  };
  G.window = G; G.self = G; G.top = G; G.parent = G; G.frames = G; G.opener = null; G.frameElement = null;
  G.document = document;
  G.name = "";
  G.closed = false;
  G.length = 0;
  G.origin = G.location.origin;
  G.isSecureContext = u.protocol === "https:";
  G.innerWidth = D.largeur; G.innerHeight = D.hauteur; G.outerWidth = D.largeur; G.outerHeight = D.hauteur;
  G.devicePixelRatio = 1; G.scrollX = 0; G.scrollY = 0; G.pageXOffset = 0; G.pageYOffset = 0;
  G.screen = { width: 1920, height: 1080, availWidth: 1920, availHeight: 1080, colorDepth: 24, pixelDepth: 24, orientation: { type: "landscape-primary", angle: 0 } };
  G.navigator = {
    userAgent: "Mozilla/5.0 (R OS) Navigateur/0.1", appName: "Netscape", appVersion: "5.0", product: "Gecko", vendor: "",
    platform: "", language: "fr", languages: ["fr", "en"], onLine: true, cookieEnabled: false, doNotTrack: "1",
    hardwareConcurrency: 2, maxTouchPoints: 0, webdriver: false, plugins: [], mimeTypes: [],
    sendBeacon() { return false; }, javaEnabled() { return false; },
    clipboard: { writeText() { return Promise.reject(new Error("refusé")); }, readText() { return Promise.reject(new Error("refusé")); } },
  };
  G.addEventListener = (t, f, o) => ajouterEcouteur("window", t, f, o);
  G.removeEventListener = (t, f) => retirerEcouteur("window", t, f);
  G.dispatchEvent = (ev) => { ev.target = G; appeler("window", G, ev); return !ev.defaultPrevented; };
  proprietesEvenements(G, "window");

  const texteJournal = (a) => a.map((x) => {
    if (typeof x === "string") return x;
    if (x instanceof Error) return x.name + ": " + x.message;
    try { return x && typeof x === "object" && !("__id" in x) ? JSON.stringify(x) : String(x); } catch (_) { return String(x); }
  }).join(" ");
  const jr = (p) => (...a) => D.journal(p + texteJournal(a));
  G.console = {
    log: jr(""), info: jr(""), debug: jr(""), warn: jr("[attention] "), error: jr("[erreur] "), trace: jr("[trace] "),
    table: jr(""), dir: jr(""), group: jr(""), groupCollapsed: jr(""), groupEnd() {}, time() {}, timeEnd() {}, timeLog() {},
    count() {}, countReset() {}, clear() {}, assert(c, ...a) { if (!c) D.journal("[assertion] " + texteJournal(a)); },
  };
  class Stockage {
    constructor() { this._m = new Map(); }
    getItem(k) { k = String(k); return this._m.has(k) ? this._m.get(k) : null; }
    setItem(k, v) { this._m.set(String(k), String(v)); }
    removeItem(k) { this._m.delete(String(k)); }
    clear() { this._m.clear(); }
    key(i) { return Array.from(this._m.keys())[i] || null; }
    get length() { return this._m.size; }
  }
  G.localStorage = new Stockage(); // en mémoire seulement : rien n'est conservé
  G.sessionStorage = new Stockage();
  G.alert = (m) => D.journal("[alerte] " + m);
  G.confirm = () => false;
  G.prompt = () => null;
  G.print = () => {};
  G.open = () => null;
  G.close = () => {};
  G.focus = G.blur = G.stop = () => {};
  G.scrollTo = G.scrollBy = G.scroll = () => {};
  G.getSelection = () => ({ rangeCount: 0, removeAllRanges() {}, addRange() {}, toString() { return ""; }, getRangeAt() { return null; } });
  G.getComputedStyle = (el) => (el && el.style) || style(0);
  G.matchMedia = (q) => {
    q = String(q);
    let ok = true;
    const mn = /min-width:\s*(\d+)/.exec(q), mx = /max-width:\s*(\d+)/.exec(q);
    if (mn) ok = ok && D.largeur >= +mn[1];
    if (mx) ok = ok && D.largeur <= +mx[1];
    if (/prefers-color-scheme:\s*dark/.test(q)) ok = false;
    if (/prefers-reduced-motion:\s*reduce/.test(q)) ok = true;
    return { matches: ok, media: q, onchange: null, addListener() {}, removeListener() {}, addEventListener() {}, removeEventListener() {}, dispatchEvent() { return true; } };
  };
  G.history = { length: 1, state: null, scrollRestoration: "auto", pushState(s) { this.state = s; }, replaceState(s) { this.state = s; }, back() {}, forward() {}, go() {} };
  G.performance = { now: () => horloge, timeOrigin: 0, timing: { navigationStart: 0 }, mark() {}, measure() {}, getEntriesByType() { return []; }, getEntriesByName() { return []; }, getEntries() { return []; } };
  G.crypto = {
    getRandomValues(a) { for (let i = 0; i < a.length; i++) a[i] = Math.floor(Math.random() * 4294967296); return a; },
    randomUUID() { const h = () => Math.floor(Math.random() * 65536).toString(16).padStart(4, "0"); return h() + h() + "-" + h() + "-4" + h().slice(1) + "-a" + h().slice(1) + "-" + h() + h() + h(); },
    subtle: {},
  };
  const refus = "Réseau désactivé pour JavaScript (R OS : programme isolé)";
  G.fetch = () => Promise.reject(new TypeError(refus));
  G.XMLHttpRequest = class {
    constructor() { this.readyState = 0; this.status = 0; this.responseText = ""; this.response = null; this.onload = null; this.onerror = null; this.onreadystatechange = null; }
    open() { this.readyState = 1; }
    setRequestHeader() {}
    getResponseHeader() { return null; }
    getAllResponseHeaders() { return ""; }
    addEventListener(t, f) { this["on" + t] = f; }
    abort() {}
    send() { setTimeout(() => { D.journal("[réseau] requête refusée"); this.readyState = 4; if (this.onreadystatechange) this.onreadystatechange(); if (this.onerror) this.onerror(new Event("error")); }, 0); }
  };
  G.WebSocket = class { constructor() { throw new Error(refus); } };
  G.EventSource = class { constructor() { throw new Error(refus); } };
  G.Worker = class { constructor() { throw new Error("Workers non pris en charge"); } };
  G.Image = class { constructor(w, h) { const i = document.createElement("img"); if (w) i.width = w; if (h) i.height = h; return i; } };
  G.Audio = class { constructor() { return document.createElement("audio"); } };
  const observateur = class { constructor(f) { this.f = f; } observe() {} unobserve() {} disconnect() {} takeRecords() { return []; } };
  G.MutationObserver = observateur; G.IntersectionObserver = observateur; G.ResizeObserver = observateur; G.PerformanceObserver = observateur;
  G.Event = Event; G.UIEvent = UIEvent; G.MouseEvent = MouseEvent; G.KeyboardEvent = KeyboardEvent; G.CustomEvent = CustomEvent;
  G.PointerEvent = MouseEvent; G.FocusEvent = UIEvent; G.InputEvent = UIEvent; G.TouchEvent = UIEvent; G.WheelEvent = MouseEvent;
  G.EventTarget = EventTarget;
  function constructeur(proto) { const f = function () { throw new TypeError("constructeur illégal"); }; f.prototype = proto; return f; }
  G.Node = constructeur(NoeudProto);
  G.Element = G.HTMLElement = constructeur(ElementProto);
  G.Text = constructeur(TexteProto);
  G.Document = G.HTMLDocument = constructeur(DocumentProto);
  G.DocumentFragment = constructeur(FragmentProto);
  for (const n of ["HTMLDivElement", "HTMLAnchorElement", "HTMLImageElement", "HTMLInputElement", "HTMLButtonElement", "HTMLFormElement", "HTMLSelectElement", "HTMLTextAreaElement", "HTMLScriptElement", "HTMLIFrameElement", "HTMLCanvasElement", "HTMLVideoElement", "HTMLTemplateElement", "SVGElement"]) G[n] = G.HTMLElement;
  Object.assign(G.Node, { ELEMENT_NODE: 1, TEXT_NODE: 3, COMMENT_NODE: 8, DOCUMENT_NODE: 9, DOCUMENT_FRAGMENT_NODE: 11 });
  G.customElements = { define() {}, get() { return undefined; }, whenDefined() { return Promise.resolve(); } };
  G.CSS = { supports() { return false; }, escape: (s) => String(s).replace(/([^\w-])/g, "\\$1") };
  G.structuredClone = (v) => JSON.parse(JSON.stringify(v));
  const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  G.btoa = (s) => {
    s = String(s); let o = "";
    for (let i = 0; i < s.length; i += 3) {
      const a = s.charCodeAt(i), b = s.charCodeAt(i + 1), c = s.charCodeAt(i + 2);
      const n = (a << 16) | ((b || 0) << 8) | (c || 0);
      o += B64[n >> 18 & 63] + B64[n >> 12 & 63] + (i + 1 < s.length ? B64[n >> 6 & 63] : "=") + (i + 2 < s.length ? B64[n & 63] : "=");
    }
    return o;
  };
  G.atob = (s) => {
    s = String(s).replace(/[^A-Za-z0-9+/]/g, ""); let o = "";
    for (let i = 0; i < s.length; i += 4) {
      const n = (B64.indexOf(s[i]) << 18) | (B64.indexOf(s[i + 1]) << 12) | ((B64.indexOf(s[i + 2]) & 63) << 6) | (B64.indexOf(s[i + 3]) & 63);
      o += String.fromCharCode(n >> 16 & 255);
      if (s[i + 2] !== undefined) o += String.fromCharCode(n >> 8 & 255);
      if (s[i + 3] !== undefined) o += String.fromCharCode(n & 255);
    }
    return o;
  };

  // ---------------------------------------------------------------- étapes
  G.__ros_fin_chargement = function () {
    etatDocument = "interactive";
    envoyer(0, new Event("DOMContentLoaded", { bubbles: true }));
    etatDocument = "complete";
    envoyer(0, new Event("readystatechange"));
    G.dispatchEvent(new Event("load"));
    G.__ros_minuteurs(1500);
  };
  G.__ros_evenement = function (type, id) {
    const b = D.balise(id);
    if (b === "input") {
      const t = (D.attr(id, "type") || "").toLowerCase();
      if (t === "checkbox") nd(id).checked = !nd(id).checked;
      if (t === "radio") nd(id).checked = true;
    }
    const empeche = envoyer(id, new MouseEvent(type, { bubbles: true, cancelable: true }));
    if (!empeche && b === "summary") { const d = nd(id).parentElement; if (d && d.localName === "details") d.open = !d.open; }
    return empeche;
  };
  const CLICS = ["click", "mousedown", "mouseup", "pointerdown", "pointerup", "touchstart", "touchend"];
  G.__ros_marquer = function () {
    const marquer = (id) => { if (typeof id === "number" && id > 0 && D.type(id) === 1) D.poserAttr(id, "data-ros-js", String(id)); };
    for (const [cle, m] of ecouteurs) if (CLICS.some((t) => m[t] && m[t].length)) marquer(cle);
    for (const [cle, m] of proprietes) if (CLICS.some((t) => m[t])) marquer(cle);
    for (const el of document.querySelectorAll("[onclick],[onmousedown],summary,input[type=checkbox],input[type=radio]")) marquer(el.__id);
    // un écouteur sur document/window/body : les éléments interactifs courants deviennent cliquables
    const global = [0, "window"].some((k) => { const m = ecouteurs.get(k); return m && CLICS.some((t) => m[t] && m[t].length); });
    if (global) for (const el of document.querySelectorAll("button,[role=button],a[href='#'],[data-toggle],[aria-controls]")) marquer(el.__id);
  };
})();
