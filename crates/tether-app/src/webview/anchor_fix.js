(() => {
    if ((location.protocol !== "http:" && location.protocol !== "https:") ||
        globalThis.__tetherWebKitAnchorFix || !CSS.supports("anchor-name", "--tether-anchor")) return;
    globalThis.__tetherWebKitAnchorFix = true;

    const marker = "data-tether-webkit-anchor-fix";
    const style = document.createElement("style");
    // 部分 WebKit 版本能定位覆盖层，却会跳过零高度锚点所关联覆盖层的绘制。
    style.textContent = `[${marker}] { min-height: 1px !important; }`;

    function apply() {
        for (const element of document.querySelectorAll(`[style*='anchor-name'], [${marker}]`)) {
            const {anchorName, pointerEvents, position, display, visibility} = getComputedStyle(element);
            const eligible = anchorName && anchorName !== "none" &&
                !element.children.length && !(element.textContent || "").trim() &&
                pointerEvents === "none" && (position === "absolute" || position === "fixed") &&
                display !== "none" && visibility !== "hidden";
            if (!eligible) {
                element.removeAttribute(marker);
            } else if (!element.hasAttribute(marker)) {
                const {width, height} = element.getBoundingClientRect();
                if (width > 0 && height === 0) element.setAttribute(marker, "");
            }
            if (element.hasAttribute(marker) && !style.isConnected) {
                (document.head || document.documentElement).append(style);
            }
        }
    }

    let timer = null;
    let syncPending = false;
    function sync(force = false) {
        if ((document.hidden && !force) || syncPending) return;
        if (timer !== null) clearTimeout(timer);
        timer = null;
        syncPending = true;
        queueMicrotask(() => {
            syncPending = false;
            if (!document.hidden || force) apply();
        });
    }

    function schedule() {
        if (document.hidden || syncPending || timer !== null) return;
        timer = setTimeout(() => {
            timer = null;
            sync();
        }, 80);
    }

    new MutationObserver(schedule).observe(document, {
        childList: true,
        characterData: true,
        subtree: true,
        attributes: true,
        attributeFilter: ["style", "class"],
    });
    const onChange = () => sync();
    for (const event of ["popstate", "hashchange"]) {
        window.addEventListener(event, onChange);
    }
    // WKWebView 从零尺寸预加载恢复时，resize 可能先于页面可见性更新。
    window.addEventListener("resize", () => sync(true));
    document.addEventListener("visibilitychange", onChange);
    sync();
})();
