"use strict";

(() => {
  const api = window.__NASOFRAME_API__ || {};
  const base = api.baseUrl || location.origin;
  const token = api.token || "";
  const status = document.getElementById("status");
  const details = document.getElementById("details");
  const deviceName = document.getElementById("device-name");
  const serverId = document.getElementById("server-id");
  const form = document.getElementById("pairing-form");
  const uri = document.getElementById("pairing-uri");
  const name = document.getElementById("device-input");
  const pairButton = document.getElementById("pair-button");
  const forgetButton = document.getElementById("forget-button");
  const message = document.getElementById("message");
  const labels = new Map([
    ["unpaired", "Bu bilgisayar henüz bir ana bilgisayara bağlı değil."],
    ["pending", "Yönetici onayı bekleniyor. Ana bilgisayarda cihaz listesinden bu koltuğu onaylayın."],
    ["connected", "Ana bilgisayara bağlı."],
    ["unreachable", "Ana bilgisayara ulaşılamıyor; yeniden deneniyor."],
    ["identity_changed", "Ana bilgisayarın kimliği değişti; güvenlik için bağlantı kesildi. Ana bilgisayarda yeni bir koltuk eşleştirmesi başlatıp yeniden eşleştirin."],
    ["revoked", "Bu koltuğun yetkisi kaldırıldı; yeniden eşleştirin."],
    ["version_mismatch", "Ana bilgisayar ile uygulama sürümleri uyumsuz; uygulamayı güncelleyin."]
  ]);
  const pairStates = new Set(["unpaired", "revoked", "identity_changed"]);
  const forgetStates = new Set([
    "pending", "connected", "unreachable", "version_mismatch", "revoked", "identity_changed"
  ]);
  let currentState = "";
  let busy = false;
  let polling = false;
  let revision = 0;
  let confirmUntil = 0;
  let confirmTimer;

  function resetConfirmation() {
    clearTimeout(confirmTimer);
    confirmUntil = 0;
    forgetButton.textContent = "Eşleşmeyi kaldır";
  }

  function render(data) {
    if (!data || !labels.has(data.status)) {
      throw new Error("Bilinmeyen koltuk durumu");
    }
    if (currentState !== data.status) resetConfirmation();
    currentState = data.status;
    status.textContent = labels.get(data.status);
    deviceName.textContent = typeof data.device_name === "string" ? data.device_name : "—";
    serverId.textContent = typeof data.server_id === "string" ? data.server_id : "—";
    details.hidden = false;
    form.hidden = !pairStates.has(data.status);
    forgetButton.hidden = !forgetStates.has(data.status);
  }

  async function request(path, body) {
    const headers = { Authorization: `Bearer ${token}` };
    const options = { method: "GET", headers, cache: "no-store", redirect: "error" };
    if (body !== undefined) {
      options.method = "POST";
      headers["Content-Type"] = "application/json";
      options.body = JSON.stringify(body);
    }
    return fetch(`${base}${path}`, options);
  }

  async function showFailure(response) {
    let text = "İşlem tamamlanamadı. Lütfen yeniden deneyin.";
    try {
      const error = await response.json();
      if (error && typeof error.message === "string" && error.message.trim()) {
        text = error.message;
      }
    } catch {
      // JSON olmayan yanıt için genel ileti korunur.
    }
    message.textContent = text;
  }

  async function poll() {
    if (polling || busy) return;
    polling = true;
    const startedAt = revision;
    try {
      const response = await request("/seat/v1/status");
      if (!response.ok) throw new Error("Durum sorgulanamadı");
      const data = await response.json();
      if (startedAt === revision && !busy) render(data);
    } catch {
      if (startedAt === revision && !busy) {
        status.textContent = "Koltuk durumu sorgulanamadı; yeniden deneniyor.";
        form.hidden = true;
        forgetButton.hidden = true;
        details.hidden = true;
        resetConfirmation();
      }
    } finally {
      polling = false;
    }
  }

  async function mutate(path, body, success) {
    busy = true;
    revision += 1;
    pairButton.disabled = true;
    forgetButton.disabled = true;
    uri.disabled = true;
    name.disabled = true;
    message.textContent = "";
    try {
      const response = await request(path, body);
      if (response.ok) {
        if (path === "/seat/v1/pair") uri.value = "";
        message.textContent = success;
      } else {
        await showFailure(response);
      }
    } catch {
      message.textContent = "İşlem tamamlanamadı. Lütfen yeniden deneyin.";
    } finally {
      busy = false;
      pairButton.disabled = false;
      forgetButton.disabled = false;
      uri.disabled = false;
      name.disabled = false;
      resetConfirmation();
      void poll();
    }
  }

  form.addEventListener("submit", (event) => {
    event.preventDefault();
    if (busy || form.hidden || !pairStates.has(currentState)) return;
    void mutate("/seat/v1/pair", {
      uri: uri.value.trim(), device_name: name.value.trim() || "Koltuk"
    }, "Eşleştirme isteği gönderildi.");
  });

  forgetButton.addEventListener("click", () => {
    if (busy || forgetButton.hidden || !forgetStates.has(currentState)) return;
    if (Date.now() >= confirmUntil) {
      resetConfirmation();
      confirmUntil = Date.now() + 5000;
      forgetButton.textContent = "Emin misiniz? Tekrar tıklayın";
      confirmTimer = setTimeout(resetConfirmation, 5000);
      return;
    }
    resetConfirmation();
    void mutate("/seat/v1/forget", {}, "Eşleştirme kaldırıldı.");
  });

  void poll();
  setInterval(() => { void poll(); }, 2000);
})();
