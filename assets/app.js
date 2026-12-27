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
