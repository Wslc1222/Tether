((expectedOrigin) => {
    if (location.origin !== expectedOrigin) return;
    const handler = window.webkit?.messageHandlers?.tetherNotify;
    if (!handler) return;

    class Notification extends EventTarget {
        static get permission() { return "granted"; }

        static requestPermission(callback) {
            const permission = Promise.resolve("granted");
            if (typeof callback === "function") permission.then(callback);
            return permission;
        }

        constructor(title, options) {
            super();
            this.title = String(title);
            this.body = String(options?.body ?? "");
            handler.postMessage(JSON.stringify({
                kind: "web_notification",
                title: this.title,
                body: this.body,
            }));
        }

        close() {}
    }

    Object.defineProperty(window, "Notification", {
        configurable: true,
        writable: true,
        value: Notification,
    });
})
