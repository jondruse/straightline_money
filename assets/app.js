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

// The plan is saved as people change it, so what comes back may be older than what they see.
const sent = new WeakMap();
const amounts = () => [...document.querySelectorAll(".amt input")];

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

document.addEventListener("htmx:beforeRequest", (event) => {
  for (const input of event.detail.elt.querySelectorAll(".amt input")) sent.set(input, input.value);
});

// Keeps what changed after the request went out, and sends it next.
document.addEventListener("htmx:beforeSwap", (event) => {
  if (event.detail.target.id !== "plan") return;
  const open = document.querySelector(".plan-bar")?.open;
  const kept = amounts().filter((input) => input.value !== (sent.get(input) ?? input.defaultValue));
  const values = kept.map((input) => [input.id, input.value, input === document.activeElement]);
  document.addEventListener("htmx:afterSettle", () => {
    const bar = document.querySelector(".plan-bar");
    if (bar && open) bar.open = true;
    for (const [id, value, isBusy] of values) {
      const input = document.getElementById(id);
      if (!input) continue;
      input.value = value;
      const save = () => input.dispatchEvent(new Event("change", { bubbles: true }));
      if (isBusy) input.addEventListener("blur", save, { once: true });
      else save();
    }
  }, { once: true });
});
