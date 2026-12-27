// Everything here is a convenience. Each page also works without it.
"use strict";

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

for (const button of document.querySelectorAll("[data-copy]")) {
  const source = document.getElementById(button.dataset.copy);
  const label = button.querySelector("span");
  const usual = label.textContent;
  button.hidden = false;
  button.addEventListener("click", async () => {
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
}

for (const button of document.querySelectorAll("[data-reveal]")) {
  const input = document.getElementById(button.dataset.reveal);
  button.hidden = false;
  button.addEventListener("click", () => {
    const show = input.type === "password";
    input.type = show ? "text" : "password";
    button.setAttribute("aria-label", show ? "Hide password" : "Show password");
    button.setAttribute("aria-pressed", String(show));
  });
}

for (const input of document.querySelectorAll("[data-meter]")) {
  const meter = document.getElementById(input.dataset.meter);
  const bar = meter.querySelector("progress");
  const words = meter.querySelector("span");
  const least = input.minLength;
  const update = () => {
    const length = [...input.value].length;
    bar.value = Math.min(length, bar.max);
    bar.classList.toggle("enough", length >= least);
    if (length === 0) words.textContent = `At least ${least} characters`;
    else if (length < least) words.textContent = `${least - length} more to go`;
    else words.textContent = length >= 16 ? "Strong" : "Good";
  };
  input.addEventListener("input", update);
  update();
}

// Some answers take a while, because they come from the bank.
for (const form of document.querySelectorAll("form[data-busy]")) {
  const button = form.querySelector("button");
  const usual = [...button.childNodes];
  form.addEventListener("submit", () => {
    button.textContent = form.dataset.busy;
    button.setAttribute("aria-busy", "true");
    // Disabling it at once would stop some browsers from sending the form.
    setTimeout(() => { button.disabled = true; });
  });
  // The page comes back like this when someone presses Back.
  addEventListener("pageshow", () => {
    button.replaceChildren(...usual);
    button.removeAttribute("aria-busy");
    button.disabled = false;
  });
}

// Shows the amount on the day under the pointer.
for (const plot of document.querySelectorAll("[data-points]")) {
  const card = plot.closest("section");
  const label = card.querySelector("[data-chart-label]");
  const value = card.querySelector("[data-chart-value]");
  const guide = plot.querySelector(".chart-guide");
  const dot = plot.querySelector(".chart-dot");
  const usual = [label.textContent, value.textContent, dot.getAttribute("cx"), dot.getAttribute("cy")];
  const points = plot.dataset.points.split(";").map((point) => point.split("|"));
  const last = Math.max(1, plot.dataset.slots - 1);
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
    const box = plot.getBoundingClientRect();
    const share = Math.max(0, (event.clientX - box.left) / box.width);
    const place = Math.min(points.length - 1, Math.round(share * last));
    const [words, amount, y] = points[place];
    show([words, amount, `${(place / last) * 100}%`, y], true);
  };
  plot.addEventListener("pointermove", move);
  plot.addEventListener("pointerdown", move);
  for (const end of ["pointerleave", "pointercancel"]) {
    plot.addEventListener(end, () => show(usual, false));
  }
}

// The plan is saved as people change it. The answer is the whole page, but only what differs
// changes on the screen, so nothing jumps and people can go on with what they were doing.
const sent = new WeakMap();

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

document.addEventListener("htmx:configRequest", (event) => {
  // The amount already has the step in it. With the button too, the server would add it again.
  if (event.detail.triggeringEvent?.type === "change") event.detail.parameters.delete("step");
  for (const input of event.detail.elt.elements ?? []) sent.set(input, input.value);
});

const isSame = (old, fresh) => old.nodeName === fresh.nodeName && old.id === fresh.id;

// Makes one element like another, and leaves alone what is the same already.
function update(old, fresh, form) {
  if (old.nodeType !== Node.ELEMENT_NODE) {
    if (old.data !== fresh.data) old.data = fresh.data;
    return;
  }
  // What people typed after the request went out stays, and is sent next.
  const known = old.form === form ? sent.get(old) : old.defaultValue;
  const isTyped = old.nodeName === "INPUT" && old.value !== known;
  for (const { name } of [...old.attributes]) {
    const isOpen = name === "open" && old.nodeName === "DETAILS";
    if (!isOpen && !fresh.hasAttribute(name)) old.removeAttribute(name);
  }
  for (const { name, value } of fresh.attributes) {
    if (old.getAttribute(name) !== value) old.setAttribute(name, value);
  }
  if (old.nodeName === "INPUT" && !isTyped && old.value !== fresh.defaultValue) {
    old.value = fresh.defaultValue;
  }
  let next = old.firstChild;
  for (const child of [...fresh.childNodes]) {
    let match = next;
    while (match && !isSame(match, child)) match = match.nextSibling;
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
}

document.addEventListener("htmx:beforeSwap", (event) => {
  const { target, xhr, requestConfig } = event.detail;
  if (!["plan", "recurring"].includes(target.id)) return;
  event.detail.shouldSwap = false;
  const page = new DOMParser().parseFromString(xhr.responseText, "text/html");
  const fresh = page.getElementById(target.id);
  // This is another page if the login ended, or if something went wrong.
  if (!fresh) return location.reload();
  const form = requestConfig.elt;
  const focused = document.activeElement?.id;
  const details = target.querySelector(".card-details");
  // An amount that changes doesn't close the details of a card.
  if (details && form.matches(".step-form")) {
    const card = page.getElementById(details.parentElement.id);
    card?.append(page.importNode(details, true));
    const button = details.parentElement.querySelector(".square");
    card?.querySelector(".square").replaceWith(page.importNode(button, true));
  }
  // Only one of a name can be open, so the old one would close the new one.
  if (form.matches(".flip")) {
    for (const item of target.querySelectorAll("details[name]")) item.removeAttribute("name");
  }
  update(target, fresh, form);
  window.htmx.process(target);
  if (!details) target.querySelector(".card-details input:not([type=hidden])")?.focus();
  // What moved to another part of the page is a new element there.
  if (focused && document.activeElement?.id !== focused && form.matches(".flip")) {
    document.getElementById(focused)?.focus({ preventScroll: true });
  }
  markBars();
});

// Without a connection, the amount goes back to the one that was saved.
document.addEventListener("htmx:sendError", (event) => {
  for (const input of event.detail.elt.querySelectorAll?.(".amt input") ?? []) {
    input.value = input.defaultValue;
  }
  const flip = event.detail.elt.closest?.(".flip")?.querySelector(".sw");
  if (flip) flip.checked = flip.defaultChecked;
});

// Shows a new look at once. The form is saved at the same time.
const looks = document.querySelectorAll("[data-look]");
for (const form of looks) {
  form.addEventListener("change", () => {
    const { classList } = document.documentElement;
    for (const [name, kind] of [["mode", "theme-"], ["accent", "accent-"]]) {
      const value = form.elements[name]?.value;
      if (!value) continue;
      for (const old of [...classList]) if (old.startsWith(kind)) classList.remove(old);
      classList.add(kind + value);
      // The menu and the settings page show the same choice.
      for (const { elements } of looks) if (elements[name]) elements[name].value = value;
    }
  });
}

// A long chart starts at today, with a few days before it.
for (const days of document.querySelectorAll("[data-days]")) {
  const today = days.querySelector("[data-today]");
  if (today) days.scrollLeft = today.offsetLeft - 2 * today.offsetWidth;
}

// On a phone, the number stays in view at the bottom once it's gone from the top.
const huge = document.querySelector("[data-huge]");
if (huge) {
  const content = huge.closest(".content");
  new IntersectionObserver(([entry]) => {
    content.classList.toggle("at-top", entry.isIntersecting);
  }).observe(huge);
}

// A bar opens the details of what it's for, without another page.
const markBars = () => {
  for (const bar of document.querySelectorAll("[data-open]")) {
    const item = document.getElementById(`item-${bar.dataset.open}`);
    bar.classList.toggle("picked", Boolean(item?.open));
  }
};
document.addEventListener("click", (event) => {
  const bar = event.target.closest?.("[data-open]");
  const item = bar && document.getElementById(`item-${bar.dataset.open}`);
  if (!item || event.metaKey || event.ctrlKey) return;
  event.preventDefault();
  item.open = true;
  item.scrollIntoView({ block: "nearest" });
  item.querySelector("summary").focus({ preventScroll: true });
});
document.addEventListener("toggle", markBars, true);
markBars();

// Only one can be open at a time, so the browser would close the new one next to the old one.
let wereOpen = null;
document.addEventListener("htmx:beforeSwap", (event) => {
  const { target } = event.detail;
  if (!["accounts", "income"].includes(target.id)) return;
  const items = [...target.querySelectorAll(".it")];
  for (const item of items) item.removeAttribute("name");
  // The other pages say themselves which one is open.
  wereOpen = target.id === "income" ? items.filter((item) => item.open).map((item) => item.id) : null;
});
document.addEventListener("htmx:afterSettle", (event) => {
  const isHere = (id) => document.getElementById(id);
  // Without the latest paycheck, there can be months in place of the pay periods.
  if (wereOpen?.some(isHere)) {
    for (const item of document.querySelectorAll(".it")) item.open = wereOpen.includes(item.id);
  }
  wereOpen = null;
  if (event.detail.target.matches(".asking")) event.detail.target.querySelector("[data-keep]")?.focus();
  markBars();
});

// "Keep it" goes back to the details of the account, without another page.
document.addEventListener("click", (event) => {
  const asking = event.target.closest?.("[data-keep]")?.closest(".asking");
  if (!asking) return;
  event.preventDefault();
  asking.replaceChildren();
  asking.closest(".it").querySelector("summary").focus();
});
