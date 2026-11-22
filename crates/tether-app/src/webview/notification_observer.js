((expectedOrigin, rule) => {
    if (location.origin !== expectedOrigin || globalThis.__tetherNotificationObserver) return;
    const handler = window.webkit?.messageHandlers?.tetherNotify;
    if (!handler || !document.documentElement) return;
    globalThis.__tetherNotificationObserver = true;

    const busySelector = [
        'button[data-testid*="stop" i]',
        'button[aria-label*="Stop" i]',
        'button[aria-label*="停止"]',
        '[aria-busy="true"][role="log"]',
        '[data-streaming="true"]',
        '[data-is-streaming="true"]',
        ...(rule?.busySelectors ?? []),
    ].join(", ");
    const replySelectors = [
        ...(rule?.latestMessageSelectors ?? []),
        '[data-message-author-role="assistant"]',
        '[data-role="assistant"]',
        'main article',
        'main [role="log"]',
    ];
    const visible = (element) => {
        if (!element.getClientRects().length) return false;
        const style = getComputedStyle(element);
        return style.visibility === "visible" && style.opacity !== "0";
    };
    const latestReply = () => {
        for (const selector of replySelectors) {
            const matches = document.querySelectorAll(selector);
            for (let i = matches.length - 1; i >= 0; i--) {
                if (!visible(matches[i])) continue;
                const text = (matches[i].innerText ?? "").trim().replace(/\s+/g, " ");
                if (text) return Array.from(text).slice(0, 120).join("");
            }
        }
        return null;
    };

    let route = location.href;
    let readyAt = performance.now() + 2500;
    let busySince = null;
    let idleSince = null;
    let armed = false;

    function sample() {
        const now = performance.now();
        if (route !== location.href) {
            route = location.href;
            readyAt = now + 2500;
            busySince = null;
            idleSince = null;
            armed = false;
        }
        if (now < readyAt) return;

        const busy = Array.from(document.querySelectorAll(busySelector)).some(visible);
        if (busy) {
            busySince ??= now;
            idleSince = null;
            armed ||= now - busySince >= 1000;
            return;
        }

        if (busySince !== null) {
            armed ||= now - busySince >= 1000;
            busySince = null;
        }
        if (!armed) return;
        idleSince ??= now;
        if (now - idleSince < 1500) return;

        armed = false;
        idleSince = null;
        handler.postMessage(JSON.stringify({
            kind: "turn_completed",
            title: null,
            body: latestReply(),
        }));
    }

    // 定时检查覆盖无 DOM 变动的 SPA 导航和防抖计时，变更观察器补捉较短的状态变化。
    new MutationObserver(sample).observe(document.documentElement, {
        subtree: true,
        childList: true,
        attributes: true,
    });
    setInterval(sample, 250);
})
