const pending = new Map();
const listeners = new Map();
const page = Array.from(crypto.getRandomValues(new Uint32Array(4))).join("-");
const send = window.webkit.messageHandlers.tetherPlugin.postMessage.bind(
    window.webkit.messageHandlers.tetherPlugin,
);
let nextId = 0;
let initialization;
let style;
const beforeDeactivate = new Set();
function registerGuard() {
    send(JSON.stringify({ generation, page, kind: "guard", enabled: beforeDeactivate.size > 0 }));
}

function theme({ appearance, css }, notify) {
    const { theme, motion_mode, reduce_motion } = appearance;
    const apply = () => {
        const root = document.documentElement;
        const previous = root.dataset.tetherTheme;
        const previousMotion = root.dataset.motion;
        root.dataset.tetherTheme = theme;
        root.dataset.motion = motion_mode;
        root.classList.toggle("dark", theme === "dark");
        root.classList.toggle("light", theme === "light");
        if (!style) {
            style = document.createElement("style");
            root.prepend(style);
        }
        style.textContent = css;
        if (notify) {
            window.dispatchEvent(new CustomEvent("appearancechange", { detail: appearance }));
        }
        if (notify && previous !== theme) {
            window.dispatchEvent(new CustomEvent("themechange", { detail: { theme } }));
        }
        if (notify && previousMotion !== motion_mode) {
            window.dispatchEvent(new CustomEvent("motionchange", { detail: { motion_mode, reduce_motion } }));
        }
    };
    if (document.documentElement) apply();
    else {
        const observer = new MutationObserver(() => {
            if (!document.documentElement) return;
            observer.disconnect();
            apply();
        });
        observer.observe(document, { childList: true });
    }
}

function request(kind, fields) {
    const id = ++nextId;
    return new Promise((resolve, reject) => {
        pending.set(id, { resolve, reject });
        try {
            send(JSON.stringify({ generation, page, id, kind, ...fields }));
        } catch {
            pending.delete(id);
            reject(Object.assign(new Error("RPC 参数无法转换为 JSON"), { code: "invalid_params" }));
        }
    });
}

function invoke(method, params = {}) {
    if (typeof method !== "string" || !/^[A-Za-z0-9_]+(?:\.[A-Za-z0-9_]+)+$/.test(method) ||
        params === null || typeof params !== "object" || Array.isArray(params)) {
        return Promise.reject(Object.assign(new Error("RPC 方法须为限定名称，参数须为 JSON 对象"), {
            code: "invalid_params",
        }));
    }
    return request("invoke", { method, params });
}

Object.defineProperty(window, "tether", {
    // 普通插件脚本可用 const tether = window.tether 建立自己的绑定。
    configurable: true,
    value: Object.freeze({
        ready() {
            return initialization ??= request("init").catch((error) => {
                initialization = undefined;
                throw error;
            });
        },
        invoke,
        onBeforeDeactivate(handler) {
            if (typeof handler !== "function") throw new TypeError("需要回调函数");
            beforeDeactivate.add(handler);
            registerGuard();
            return () => {
                if (beforeDeactivate.delete(handler)) registerGuard();
            };
        },
        subscribe(topics) {
            return invoke("events.subscribe", { topics });
        },
        postMessage(payload) {
            return invoke("webview.post_message", { payload });
        },
        on(event, listener) {
            if (!listeners.has(event)) listeners.set(event, new Set());
            const callbacks = listeners.get(event);
            callbacks.add(listener);
            return () => {
                callbacks.delete(listener);
                if (!callbacks.size && listeners.get(event) === callbacks) listeners.delete(event);
            };
        },
    }),
});

Object.defineProperty(window, "__tetherHostDeliver", {
    value(message) {
        if (message.generation !== generation || message.page !== page) return;
        if (message.flush !== undefined) {
            const respond = ok => send(JSON.stringify({ generation, page, kind: "flushed", token: message.flush, ok }));
            Promise.all([...beforeDeactivate].map(fn => Promise.resolve().then(() => fn())))
                .then(results => respond(results.every(value => value !== false)), () => respond(false));
        } else if (message.theme) {
            theme(message.theme, true);
        } else if (message.event) {
            for (const listener of [...(listeners.get(message.event) ?? [])]) {
                try {
                    listener(message.params);
                } catch (error) {
                    console.error(error);
                }
            }
        } else {
            const callbacks = pending.get(message.id);
            if (!callbacks) return;
            pending.delete(message.id);
            if (message.error) {
                callbacks.reject(Object.assign(new Error(message.error.message), {
                    code: message.error.code,
                }));
            } else {
                callbacks.resolve(message.result);
            }
        }
    },
});


theme(initialTheme, false);
send(JSON.stringify({ generation, page, kind: "hello" }));
