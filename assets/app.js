// Everything here is a convenience. Each page also works without it.
"use strict";

const html = document.documentElement;
const getApp = () => document.getElementById("app");

// ---- Pages change in place ----
//
// htmx sends each form and link inside #app, and the server answers with a whole page. Only what
// differs changes on the screen, so nothing jumps, and people can go on with what they were doing.

// What is in the address of the page on the screen.
const addressOf = ({ pathname, search }) => pathname + search;
let here = addressOf(location);
// Counts the pages that people asked for. An answer for a page that they left is too late.
let turn = 0;
const turns = new WeakMap();
// What a form held when it was sent.
const sent = new WeakMap();

const isCheck = (field) => field.type === "checkbox" || field.type === "radio";
const isField = (node) => ["INPUT", "SELECT", "TEXTAREA"].includes(node.nodeName);

const valueOf = (field) => (isCheck(field) ? field.checked : field.value);

// What a field holds before anyone changes it.
function usualOf(field) {
  if (isCheck(field)) return field.defaultChecked;
  if (field.nodeName !== "SELECT") return field.defaultValue;
  const options = [...field.options];
  return (options.findLast((option) => option.defaultSelected) ?? options[0])?.value ?? "";
}

function setValue(field, value) {
  if (valueOf(field) === value) return;
  if (isCheck(field)) field.checked = value;
  else field.value = value;
}

// Two elements are for the same thing if these agree.
const isSame = (old, fresh) =>
  old.nodeName === fresh.nodeName &&
  old.id === fresh.id &&
  old.dataset?.key === fresh.dataset?.key &&
  old.getAttribute?.("aria-labelledby") === fresh.getAttribute?.("aria-labelledby") &&
  (old.nodeName !== "FORM" || old.getAttribute("action") === fresh.getAttribute("action")) &&
  (old.nodeName !== "INPUT" || (old.name === fresh.name && old.type === fresh.type));

// Finds the element that `child` replaces, at `next` or after it.
function findMatch(next, child, later) {
  // Text has no name. To look further for it would remove the elements before it.
  if (child.nodeType !== Node.ELEMENT_NODE) return next && isSame(next, child) ? next : null;
  for (let match = next; match; match = match.nextSibling) {
    if (isSame(match, child)) return match;
    // An element that the new page still has must stay.
    const isKept = (match.id || match.dataset?.key) && later.some((other) => isSame(match, other));
    if (isKept) return null;
  }
  return null;
}

// Makes one element like another, and leaves alone what is the same already.
function update(old, fresh, form) {
  if (old.nodeType !== Node.ELEMENT_NODE) {
    if (old.data !== fresh.data) old.data = fresh.data;
    return;
  }
  // What people typed after the request went out stays, and so does what is in another form.
  const known = isField(old) && (form && old.form === form ? sent.get(old) : usualOf(old));
  const isTyped = isField(old) && valueOf(old) !== known;
  // What people opened stays open. A small form that did its work closes.
  const isDone = form && old.matches(".tuck, .category") && old.contains(form);
  for (const { name } of [...old.attributes]) {
    const isOpen = name === "open" && old.nodeName === "DETAILS" && !isDone;
    if (!isOpen && !fresh.hasAttribute(name)) old.removeAttribute(name);
  }
  for (const { name, value } of fresh.attributes) {
    if (old.getAttribute(name) !== value) old.setAttribute(name, value);
  }
  let next = old.firstChild;
  const children = [...fresh.childNodes];
  for (const [place, child] of children.entries()) {
    const match = findMatch(next, child, children.slice(place + 1));
    if (!match) {
      old.insertBefore(document.importNode(child, true), next);
      continue;
    }
    while (next !== match) {
      const gone = next;
      next = next.nextSibling;
      gone.remove();
    }
    next = match.nextSibling;
    update(match, child, form);
  }
  while (next) {
    const gone = next;
    next = next.nextSibling;
    gone.remove();
  }
  if (isField(old) && !isTyped && old.type !== "file") setValue(old, usualOf(fresh));
}

// An amount or a switch that changes doesn't close the details of a card.
function keepDetails(old, fresh, form) {
  const details = old.querySelector(".card-details");
  if (!details || !form?.matches(".step-form, .flip")) return;
  const card = fresh.querySelector(`#${CSS.escape(details.parentElement.id)}`);
  if (!card || card.querySelector(".card-details")) return;
  card.append(details.cloneNode(true));
  const button = details.parentElement.querySelector(".square");
  if (button) card.querySelector(".square")?.replaceWith(button.cloneNode(true));
}

const go = (url) => (url.href === location.href ? location.reload() : location.assign(url));

// Remembers how far down this page is, for the Back button.
function remember() {
  clearTimeout(remember.soon);
  history.scrollRestoration = "manual";
  history.replaceState({ y: scrollY }, "");
}

// Puts an answer from the server on the screen.
// `isAnswer`: a form was refused, or failed. Then the page has no address of its own.
// `isBack`: the browser already changed the address, and the page was `y` down.
function show(text, address, { elt, isAnswer = false, isBack = false, y = 0 } = {}) {
  const page = new DOMParser().parseFromString(text, "text/html");
  const fresh = page.getElementById("app");
  const old = getApp();
  const url = new URL(address, location.href);
  const link = elt?.closest("a");
  url.hash = isBack ? location.hash : (link?.hash ?? "");
  // After an update, the styles and this script are old too.
  const isOld = page.documentElement.dataset.build !== html.dataset.build;
  if (!isAnswer && (!fresh || !old || isOld)) return go(url);
  if (!fresh || !old) {
    // A message such as "That page was out of date", without the menu around it.
    document.title = page.title;
    document.body.replaceChildren(...page.body.childNodes);
    return scrollTo(0, 0);
  }

  const form = elt?.closest("form");
  // Something that saves by itself is no reason for another address.
  const isQuiet = elt?.matches("[hx-get], [hx-post]") && !elt.matches("[hx-replace-url]");
  const isHere = isAnswer || url.pathname === here.split("?")[0];
  const isAgain = addressOf(url) === here;
  const focused = document.activeElement?.id;
  const hadDetails = old.querySelector(".card-details");

  if (!isBack) remember();
  if (isHere) {
    keepDetails(old, fresh, form);
    // Only one of a name can be open, so an old one would close the new one.
    for (const item of old.querySelectorAll("details[name]")) item.removeAttribute("name");
  } else {
    turn += 1;
    old.querySelector("#me:popover-open")?.hidePopover();
    const content = fresh.querySelector(".content");
    old.querySelector(".content").replaceChildren(...document.importNode(content, true).childNodes);
  }
  update(old, fresh, form);
  document.title = page.title;
  for (const name of [...html.classList]) {
    if (/^(theme|accent)-/.test(name)) html.classList.remove(name);
  }
  html.classList.add(...page.documentElement.classList);
  for (const meta of document.querySelectorAll("meta[name=theme-color]")) meta.remove();
  document.head.append(...page.querySelectorAll("meta[name=theme-color]"));

  if (!isBack && !isAnswer && !(isHere && isQuiet)) {
    const isNew = !isHere || (link && !isAgain);
    history[isNew ? "pushState" : "replaceState"]({ y: scrollY }, "", url);
  }
  if (!isAnswer && !(isHere && isQuiet)) here = addressOf(url);
  window.htmx.process(old);
  prepare(!isHere || (link && !isQuiet));

  const place = url.hash && document.getElementById(decodeURIComponent(url.hash.slice(1)));
  const wrong = isAnswer && old.querySelector("[aria-invalid=true]");
  if (isBack) scrollTo(0, y);
  else if (place) place.scrollIntoView();
  else if (!isHere || (link && isAgain && !isQuiet)) scrollTo(0, 0);
  // The page says what a button did, sometimes far above that button.
  else if (form && !isQuiet) {
    old.querySelector(".note[role=status], .content [role=alert]")?.scrollIntoView({ block: "nearest" });
  }
  if (!isBack) remember();
  const done = isHere && form?.isConnected && form.closest("details:not([open])");
  if (wrong) wrong.focus();
  else if (done && !isQuiet) done.querySelector("summary").focus({ preventScroll: true });
  else if (!isHere) {
    const first = old.querySelector(".content [autofocus]") ?? old.querySelector(".content");
    first.focus({ preventScroll: true });
  } else if (!hadDetails && old.querySelector(".card-details")) {
    old.querySelector(".card-details input:not([type=hidden])")?.focus();
  } else if (focused && document.activeElement?.id !== focused) {
    // What moved to another part of the page is a new element there.
    document.getElementById(focused)?.focus({ preventScroll: true });
  }
}

document.addEventListener("htmx:configRequest", (event) => {
  const { elt, parameters, triggeringEvent } = event.detail;
  const form = elt.closest("form");
  // The amount already has the step in it. With the button too, the server would add it again.
  if (form?.matches(".step-form") && triggeringEvent?.type === "change") parameters.delete("step");
  for (const field of form?.elements ?? []) if (isField(field)) sent.set(field, valueOf(field));
});

document.addEventListener("htmx:beforeSend", (event) => {
  const { elt, xhr } = event.detail;
  if (elt.nodeName === "A") turn += 1;
  turns.set(xhr, turn);
});

document.addEventListener("htmx:beforeSwap", (event) => {
  const { target, xhr, requestConfig } = event.detail;
  const { elt } = requestConfig;
  document.querySelector(".lost")?.remove();
  // Some parts are smaller than a page, and htmx puts them in their place.
  if (target.id !== "app" || elt.closest("[hx-swap=none]")) return;
  event.detail.shouldSwap = false;
  event.detail.isError = false;
  if (turns.get(xhr) !== turn) return;
  const isRefused = xhr.status >= 400 && requestConfig.verb !== "get";
  const isAnswer = isRefused || xhr.getResponseHeader("x-form-answer") !== null;
  show(xhr.responseText, xhr.responseURL, { elt, isAnswer });
});

addEventListener("popstate", async (event) => {
  // Only the part after # changed.
  if (addressOf(location) === here) return;
  clearTimeout(remember.soon);
  turn += 1;
  const mine = turn;
  const y = event.state?.y ?? 0;
  try {
    const answer = await fetch(location.href);
    const text = await answer.text();
    if (mine === turn) show(text, answer.url, { isBack: true, y });
  } catch {
    location.reload();
  }
});

addEventListener("scroll", () => {
  clearTimeout(remember.soon);
  if (addressOf(location) === here) remember.soon = setTimeout(remember, 200);
}, { passive: true });

// After a real load, the browser knows best where the page was.
addEventListener("pagehide", () => { history.scrollRestoration = "auto"; });
addEventListener("pageshow", (event) => {
  if (event.persisted) history.scrollRestoration = "manual";
});

// One click is enough while a form is on its way.
document.addEventListener("submit", (event) => {
  if (!event.target.matches(".htmx-request:not(.step-form, .filters)")) return;
  event.preventDefault();
  event.stopImmediatePropagation();
}, true);

// Without a connection, everything goes back to what was saved.
document.addEventListener("htmx:sendError", (event) => {
  const { elt } = event.detail;
  const form = elt.closest("form");
  if (form?.matches(".step-form, .flip")) {
    for (const field of form.querySelectorAll(".amt input, .sw")) setValue(field, usualOf(field));
  }
  document.querySelector(".lost")?.remove();
  const note = document.createElement("div");
  note.className = "note attention lost";
  note.setAttribute("role", "alert");
  note.textContent = form
    ? "Straightline didn’t answer, so your change may not be saved. Try again."
    : "Straightline didn’t answer. Try again.";
  document.body.append(note);
});

// ---- Buttons ----

// Browsers allow navigator.clipboard only over HTTPS, and home servers often use plain HTTP.
async function copyText(text) {
  if (window.isSecureContext && navigator.clipboard) {
    return navigator.clipboard.writeText(text);
  }
  const box = document.createElement("textarea");
  box.value = text;
  box.readOnly = true;
  box.style.position = "fixed";
  box.style.opacity = "0";
  document.body.append(box);
  box.select();
  const copied = document.execCommand("copy");
  box.remove();
  if (!copied) throw new Error("copying was refused");
}

document.addEventListener("click", async (event) => {
  const button = event.target.closest?.("[data-copy]");
  if (!button) return;
  const source = document.getElementById(button.dataset.copy);
  const label = button.querySelector("span");
  button.dataset.usual ??= label.textContent;
  const usual = button.dataset.usual;
  try {
    await copyText(source.value ?? source.textContent);
    label.textContent = "Copied";
  } catch {
    const range = document.createRange();
    range.selectNodeContents(source);
    getSelection().removeAllRanges();
    getSelection().addRange(range);
    source.select?.();
    label.textContent = "Press Ctrl+C";
  }
  button.focus();
  setTimeout(() => { label.textContent = usual; }, 2500);
});

document.addEventListener("click", (event) => {
  const button = event.target.closest?.("[data-reveal]");
  if (!button) return;
  const input = document.getElementById(button.dataset.reveal);
  const show = input.type === "password";
  input.type = show ? "text" : "password";
  button.setAttribute("aria-label", show ? "Hide password" : "Show password");
  button.setAttribute("aria-pressed", String(show));
});

function measure(input) {
  const meter = document.getElementById(input.dataset.meter);
  const bar = meter.querySelector("progress");
  const words = meter.querySelector("span");
  const least = input.minLength;
  const length = [...input.value].length;
  bar.value = Math.min(length, bar.max);
  bar.classList.toggle("enough", length >= least);
  if (length === 0) words.textContent = `At least ${least} characters`;
  else if (length < least) words.textContent = `${least - length} more to go`;
  else words.textContent = length >= 16 ? "Strong" : "Good";
}
document.addEventListener("input", (event) => {
  if (event.target.matches("[data-meter]")) measure(event.target);
});

// Some answers take a while, because they come from the bank.
const busy = new Map();
document.addEventListener("submit", (event) => {
  const form = event.target;
  const button = form.matches("[data-busy]") && form.querySelector("button");
  if (!button) return;
  busy.set(button, [...button.childNodes]);
  button.textContent = form.dataset.busy;
  button.setAttribute("aria-busy", "true");
  // Disabling it at once would stop some browsers from sending the form.
  setTimeout(() => { if (busy.has(button)) button.disabled = true; });
});
function rest() {
  for (const [button, usual] of busy) {
    // A new page already has its own words for the button.
    if (button.hasAttribute("aria-busy")) button.replaceChildren(...usual);
    button.removeAttribute("aria-busy");
    button.disabled = false;
  }
  busy.clear();
}
document.addEventListener("htmx:afterRequest", (event) => {
  if (event.detail.elt.matches("[data-busy]")) rest();
});
// The page comes back like this when someone presses Back.
addEventListener("pageshow", rest);

// Many clicks on plus or minus become one change. Without this, each click sends the form.
document.addEventListener("click", (event) => {
  const button = event.target.closest?.("[data-step]");
  const input = button?.parentElement.querySelector("input");
  const typed = input?.value.replace(/[$,\s]/g, "") || "0";
  if (!window.htmx || !input || !/^\d+(\.\d*)?$/.test(typed)) return;
  event.preventDefault();
  const [whole, rest] = typed.split(".");
  const more = button.dataset.step === "more";
  const most = Math.max(Number(input.dataset.most), Number(typed));
  const next = Number(whole) + (more ? 25 : -25);
  if (next < 0) input.value = "0";
  else if (more && next > most) input.value = Number(typed) === most ? typed : input.dataset.most;
  else input.value = rest ? `${next}.${rest}` : String(next);
  input.dispatchEvent(new Event("change", { bubbles: true }));
});

// Shows a new look at once. The form is saved at the same time.
document.addEventListener("change", (event) => {
  const form = event.target.closest("[data-look]");
  if (!form) return;
  for (const [name, kind] of [["mode", "theme-"], ["accent", "accent-"]]) {
    const value = form.elements[name]?.value;
    if (!value) continue;
    for (const old of [...html.classList]) if (old.startsWith(kind)) html.classList.remove(old);
    html.classList.add(kind + value);
    // The menu and the settings page show the same choice.
    for (const { elements } of document.querySelectorAll("[data-look]")) {
      if (elements[name]) elements[name].value = value;
    }
  }
});

// A bar opens the details of what it's for, without another page.
function markBars() {
  for (const bar of document.querySelectorAll("[data-open]")) {
    const item = document.getElementById(`item-${bar.dataset.open}`);
    bar.classList.toggle("picked", Boolean(item?.open));
  }
}
document.addEventListener("click", (event) => {
  const bar = event.target.closest?.("[data-open]");
  const item = bar && document.getElementById(`item-${bar.dataset.open}`);
  if (!item || event.metaKey || event.ctrlKey) return;
  event.preventDefault();
  // Otherwise htmx would ask for the page too.
  event.stopImmediatePropagation();
  item.open = true;
  item.scrollIntoView({ block: "nearest" });
  item.querySelector("summary").focus({ preventScroll: true });
}, true);
document.addEventListener("toggle", markBars, true);

// "Keep it" goes back to the details of the account, without another page.
document.addEventListener("click", (event) => {
  const asking = event.target.closest?.("[data-keep]")?.closest(".asking");
  if (!asking) return;
  event.preventDefault();
  event.stopImmediatePropagation();
  asking.replaceChildren();
  asking.closest(".it").querySelector("summary").focus();
}, true);
document.addEventListener("htmx:afterSettle", (event) => {
  if (event.detail.target.matches(".asking")) event.detail.target.querySelector("[data-keep]")?.focus();
});

// ---- What a page needs before people use it ----

// Shows the amount on the day under the pointer.
const plots = new WeakSet();
function watchPlot(plot) {
  if (plots.has(plot)) return;
  plots.add(plot);
  const card = plot.closest("section");
  const label = card.querySelector("[data-chart-label]");
  const value = card.querySelector("[data-chart-value]");
  const guide = plot.querySelector(".chart-guide");
  const dot = plot.querySelector(".chart-dot");
  let usual = null;
  const show = ([words, amount, x, y], guided) => {
    label.textContent = words;
    value.textContent = amount;
    dot.setAttribute("cx", x);
    dot.setAttribute("cy", y);
    guide.setAttribute("x1", x);
    guide.setAttribute("x2", x);
    guide.style.visibility = guided ? "visible" : "";
  };
  const move = (event) => {
    usual ??= [label.textContent, value.textContent, dot.getAttribute("cx"), dot.getAttribute("cy")];
    const points = plot.dataset.points.split(";").map((point) => point.split("|"));
    const last = Math.max(1, plot.dataset.slots - 1);
    const box = plot.getBoundingClientRect();
    const share = Math.max(0, (event.clientX - box.left) / box.width);
    const place = Math.min(points.length - 1, Math.round(share * last));
    const [words, amount, y] = points[place];
    show([words, amount, `${(place / last) * 100}%`, y], true);
  };
  plot.addEventListener("pointermove", move);
  plot.addEventListener("pointerdown", move);
  for (const end of ["pointerleave", "pointercancel"]) {
    plot.addEventListener(end, () => {
      if (usual) show(usual, false);
      usual = null;
    });
  }
}

// On a phone, the number stays in view at the bottom once it's gone from the top.
let huge = null;
const seen = new IntersectionObserver((entries) => {
  html.classList.toggle("at-top", entries.at(-1).isIntersecting);
});

// `isNew`: this is another page, and not a change on the same one.
function prepare(isNew) {
  for (const button of document.querySelectorAll("[data-copy], [data-reveal]")) button.hidden = false;
  for (const input of document.querySelectorAll("[data-meter]")) measure(input);
  for (const plot of document.querySelectorAll("[data-points]")) watchPlot(plot);
  // A long chart starts at today, with a few days before it.
  for (const days of isNew ? document.querySelectorAll("[data-days]") : []) {
    const today = days.querySelector("[data-today]");
    days.scrollLeft = today ? today.offsetLeft - 2 * today.offsetWidth : 0;
  }
  const number = document.querySelector("[data-huge]");
  if (number !== huge) {
    if (huge) seen.unobserve(huge);
    if (number) seen.observe(number);
    huge = number;
  }
  markBars();
}
prepare(true);
