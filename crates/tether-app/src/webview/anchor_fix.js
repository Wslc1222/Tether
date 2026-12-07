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

    let scheduled = false;
    function schedule() {
        if (scheduled) return;
        scheduled = true;
        queueMicrotask(() => {
            scheduled = false;
            apply();
        });
    }

    new MutationObserver(schedule).observe(document, {
        childList: true,
        subtree: true,
        attributes: true,
        attributeFilter: ["style"],
    });
    for (const event of ["resize", "popstate", "hashchange"]) {
        window.addEventListener(event, schedule);
    }
    document.addEventListener("visibilitychange", schedule);
    schedule();
})();
