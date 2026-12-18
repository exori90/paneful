// Sends the open windows and their tabs to Paneful's helper, which keeps them in
// %LOCALAPPDATA%\paneful\tabs\<browser>.json. Chrome locks its own session file
// while it runs, so this is how Paneful learns the tabs. Nothing leaves the PC.

const HOST = "com.paneful.tabs";

function browserExe() {
  const brands = (navigator.userAgentData?.brands ?? []).map((b) => b.brand);
  if (brands.includes("Microsoft Edge")) return "msedge.exe";
  if (brands.includes("Brave")) return "brave.exe";
  if (brands.includes("Opera")) return "opera.exe";
  if (brands.includes("Vivaldi")) return "vivaldi.exe";
  return "chrome.exe";
}

async function send() {
  const windows = await chrome.windows.getAll({ populate: true, windowTypes: ["normal"] });
  const message = {
    browser: browserExe(),
    windows: windows
      .filter((w) => !w.incognito)
      .map((w) => ({
        left: w.left,
        top: w.top,
        width: w.width,
        height: w.height,
        state: w.state,
        tabs: (w.tabs ?? []).map((t) => ({ url: t.url || t.pendingUrl || "", title: t.title || "", active: t.active })),
      })),
  };
  try {
    await chrome.runtime.sendNativeMessage(HOST, message);
  } catch (e) {
    console.warn("Paneful helper not reachable:", e);
  }
}

// Many events come in bursts (a window with 20 tabs opening), so wait for quiet.
let timer;
function soon() {
  clearTimeout(timer);
  timer = setTimeout(send, 1500);
}

for (const ev of [
  chrome.tabs.onCreated,
  chrome.tabs.onRemoved,
  chrome.tabs.onUpdated,
  chrome.tabs.onMoved,
  chrome.tabs.onAttached,
  chrome.tabs.onDetached,
  chrome.tabs.onActivated,
  chrome.windows.onCreated,
  chrome.windows.onRemoved,
  chrome.windows.onBoundsChanged,
]) {
  ev.addListener(soon);
}

// Also now and then, so Paneful can tell the list is current.
chrome.alarms.create("paneful", { periodInMinutes: 1 });
chrome.alarms.onAlarm.addListener(send);
chrome.runtime.onStartup.addListener(soon);
chrome.runtime.onInstalled.addListener(soon);
