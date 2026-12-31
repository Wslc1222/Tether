(() => {
    if ((location.protocol !== "http:" && location.protocol !== "https:") ||
        globalThis.__tetherWebKitAnchorFix || !CSS.supports("anchor-name", "--tether-anchor")) return;
    globalThis.__tetherWebKitAnchorFix = true;

    const marker = "data-tether-webkit-anchor-fix";
    const selector = `[style*='anchor-name'], [${marker}]`;
    const style = document.createElement("style");
    // 部分 WebKit 版本能定位覆盖层，却会跳过零高度锚点所关联覆盖层的绘制。
    style.textContent = `[${marker}] { min-height: 1px !important; }`;

    const marked = new Set();
    const unmarked = new Set();
    const subtrees = new Set();
    const changed = new Set();
    function apply(full) {
        for (const element of marked) {
            if (element.isConnected === false) marked.delete(element);
        }
        const candidates = new Set(marked);
        // 祖先切换样式时，只复查其下已知的锚点，避免从 body 重新扫描页面。
        if (full) unmarked.clear();
        for (const element of unmarked) {
            if (element.isConnected === false) unmarked.delete(element);
            else if (changed.size) {
                for (let node = element; node; node = node.parentElement) {
                    if (changed.has(node)) {
                        candidates.add(element);
                        break;
                    }
                }
            }
        }
        for (const root of full ? [document] : subtrees) {
            if (root.isConnected === false) continue;
            if (root.matches?.(selector)) candidates.add(root);
            for (const element of root.querySelectorAll(selector)) candidates.add(element);
        }
        subtrees.clear();
        for (const element of changed) {
            if (element.isConnected !== false && element.matches(selector)) candidates.add(element);
        }
        changed.clear();

        const add = [], remove = [];
        for (const element of candidates) {
            unmarked.delete(element);
            const {anchorName, pointerEvents, position, display, visibility} = getComputedStyle(element);
            const eligible = anchorName && anchorName !== "none" &&
                !element.children.length && !(element.textContent || "").trim() &&
                pointerEvents === "none" && (position === "absolute" || position === "fixed") &&
                display !== "none" && visibility !== "hidden";
            if (element.hasAttribute(marker)) {
                if (eligible) marked.add(element);
                else {
                    remove.push(element);
                    if (element.matches?.("[style*='anchor-name']")) unmarked.add(element);
                }
            } else {
                marked.delete(element);
                if (element.matches && !element.matches(selector)) continue;
                unmarked.add(element);
                if (!eligible) continue;
                const {width, height} = element.getBoundingClientRect();
                if (width > 0 && height === 0) add.push(element);
            }
        }
        // 所有样式和尺寸读取完成后，再一起提交 DOM 变更。
        for (const element of remove) {
            element.removeAttribute(marker);
            marked.delete(element);
        }
        for (const element of add) {
            element.setAttribute(marker, "");
            unmarked.delete(element);
            marked.add(element);
        }
        if (marked.size && !style.isConnected) {
            (document.head || document.documentElement).append(style);
        }
    }

    let timer = null;
    let syncPending = false;
    function sync(force = false, full = true) {
        if ((document.hidden && !force) || syncPending) return;
        if (timer !== null) clearTimeout(timer);
        timer = null;
        syncPending = true;
        queueMicrotask(() => {
            syncPending = false;
            if (!document.hidden || force) apply(full);
        });
    }

    function schedule(batch = []) {
        if (document.hidden || syncPending) return;
        for (const record of batch) {
            if (record.type === "attributes") {
                changed.add(record.target);
            } else if (record.type === "childList") {
                if (record.target.nodeType === 1) changed.add(record.target);
                for (const node of record.addedNodes) {
                    if (node.nodeType === 1) subtrees.add(node);
                }
            } else if (record.target.parentElement) {
                changed.add(record.target.parentElement);
            }
        }
        if (timer !== null) return;
        timer = setTimeout(() => {
            timer = null;
            sync(false, false);
        }, 80);
    }

    const observer = new MutationObserver(schedule);
    const observerOptions = {
        childList: true,
        characterData: true,
        subtree: true,
        attributes: true,
        attributeFilter: ["style", "class"],
    };
    let observing = false;
    function pause() {
        if (!observing) return;
        observer.disconnect();
        observing = false;
        if (timer !== null) {
            clearTimeout(timer);
            timer = null;
        }
    }
    function resume() {
        if (observing || document.hidden) return;
        observer.observe(document, observerOptions);
        observing = true;
    }

    const onChange = () => sync();
    const onVisibilityChange = () => {
        if (document.hidden) {
            pause();
        } else {
            resume();
            sync(false, false);
        }
    };
    for (const event of ["popstate", "hashchange"]) {
        window.addEventListener(event, onChange);
    }
    // WKWebView 从零尺寸预加载恢复时，resize 可能先于页面可见性更新。
    window.addEventListener("resize", () => sync(true));
    document.addEventListener("visibilitychange", onVisibilityChange);
    if (!document.hidden) resume();
    sync();
})();
