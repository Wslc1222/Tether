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
    const authorSelector = (role) => [
        `[data-message-author-role="${role}"]`,
        `[data-role="${role}"]`,
        `[data-author-role="${role}"]`,
        `[data-sender="${role}"]`,
    ].join(", ");
    const incomingSelector = [...(rule?.incomingMessageSelectors ?? []), authorSelector("assistant")].join(", ");
    const outgoingSelector = [...(rule?.outgoingMessageSelectors ?? []), authorSelector("user")].join(", ");
    const containerSelectors = [...(rule?.messageContainerSelectors ?? []), 'main [role="log"]', "main"];
    const editorSelector = '[contenteditable="true"], textarea';
    const excludedSelector = [
        "aside", "nav", "header", "footer", "form",
        '[role="dialog"]', '[role="alertdialog"]', '[role="menu"]', '[role="listbox"]',
        '[role="tooltip"]', '[role="status"]', '[role="alert"]',
        editorSelector, "input", "button", "script", "style", "[data-tether-page-hidden]",
        '[role="button"]', "svg", '[aria-hidden="true"]', "[hidden]",
    ].join(", ");
    const submitSelector = [
        'button[type="submit"]', 'input[type="submit"]', 'form button:not([type])',
        'button[data-testid*="send" i]', 'button[aria-label*="send" i]', 'button[aria-label*="发送"]',
    ].join(", ");
    const rowSelector = 'article, [role="listitem"], [data-message-id], .bubble, .message-bubble';
    const blockSelector = "article, blockquote, br, div, h1, h2, h3, h4, h5, h6, li, p, pre, section, tr";
    const onlyTimestamp = /^(?:(?:上午|下午|凌晨|中午|晚上)\s*)?\d{1,2}:\d{2}(?::\d{2})?(?:\s*[ap]m)?$|^(?:刚刚|昨天|[.…\s]+)$/i;
    const normalize = (text) => text.replace(/\s+/g, " ").trim();
    const snippet = (text) => text ? Array.from(text).slice(0, 120).join("") : null;
    const styleOf = (element) => typeof getComputedStyle === "function" ? getComputedStyle(element) : null;
    const visible = (element) => {
        if (element.getClientRects && !element.getClientRects().length) return false;
        const style = styleOf(element);
        return style?.display !== "none" && style?.visibility !== "hidden" &&
            style?.visibility !== "collapse" && style?.opacity !== "0";
    };
    const messageContainer = () => {
        for (const selector of containerSelectors) {
            const container = Array.from(document.querySelectorAll(selector))
                .find((element) => visible(element) && !element.closest?.(excludedSelector));
            if (container) return container;
        }
        return null;
    };
    function messageText(element, textNodes) {
        if (!element.childNodes) return normalize(element.innerText ?? "");
        const parts = [];
        function read(node) {
            if (node.nodeType === 3) {
                parts.push(node.nodeValue);
                if (node.nodeValue.trim()) textNodes?.push(node);
                return;
            }
            if (node.nodeType !== 1 || node.matches?.(excludedSelector + ", time")) return;
            const block = node.matches?.(blockSelector);
            if (block) parts.push(" ");
            for (const child of node.childNodes) read(child);
            if (block) parts.push(" ");
        }
        read(element);
        return normalize(parts.join(""));
    }
    const latestReply = () => {
        for (const selector of replySelectors) {
            const matches = document.querySelectorAll(selector);
            for (let i = matches.length - 1; i >= 0; i--) {
                const element = matches[i];
                if (!visible(element) || element.closest?.(excludedSelector) || element.closest?.(outgoingSelector)) continue;
                const text = messageText(element);
                if (text) return text;
            }
        }
        return null;
    };
    // 数值兜底供没有 Node 全局对象的 JavaScriptCore 测试环境使用。
    const following = globalThis.Node?.DOCUMENT_POSITION_FOLLOWING ?? 4;
    const containedBy = globalThis.Node?.DOCUMENT_POSITION_CONTAINED_BY ?? 16;
    const disconnected = globalThis.Node?.DOCUMENT_POSITION_DISCONNECTED ?? 1;
    const isAfter = (previous, element) => {
        if (!previous) return true;
        const position = previous.compareDocumentPosition?.(element) ?? 0;
        return (position & following) !== 0 && (position & (containedBy | disconnected)) === 0;
    };
    const isBubble = (element, container) =>
        element !== container && container.contains?.(element) &&
        !element.closest?.(excludedSelector) && !element.querySelector?.(editorSelector + ", input") &&
        visible(element);

    function lastBubble(container) {
        // 沿最后一条可见消息的分支查找，避免把承载多条消息的布局容器当成气泡。
        function find(element) {
            if (!visible(element) || element.closest?.(excludedSelector)) return null;
            if (element.matches?.(rowSelector) && isBubble(element, container)) {
                const text = messageText(element);
                if (text && !onlyTimestamp.test(text)) return element;
            }
            const children = element.children ?? [];
            for (let i = children.length - 1; i >= 0; i--) {
                const found = find(children[i]);
                if (found) return found;
            }
            if (!isBubble(element, container)) return null;
            const text = messageText(element);
            return text && !onlyTimestamp.test(text) ? element : null;
        }
        return find(container);
    }
    function rightAligned(element, container, bounds, textNodes) {
        const flexEnd = (value) => value === "flex-end" || value === "end";
        for (let node = element; node && node !== container; node = node.parentElement) {
            const style = styleOf(node);
            const parentStyle = node.parentElement ? styleOf(node.parentElement) : null;
            if ((flexEnd(style?.justifyContent) && !style?.flexDirection?.startsWith("column")) ||
                (flexEnd(style?.alignSelf) && !parentStyle?.flexDirection?.startsWith("row"))) {
                return true;
            }
        }
        if (!bounds?.width) return false;
        let rect = element.getBoundingClientRect?.();
        if (rect && rect.width >= bounds.width * 0.78 && textNodes.length && document.createRange) {
            // 通栏行的边缘可能与容器重合，用正文的实际内容盒判断对齐方向。
            const range = document.createRange();
            let left = Infinity, right = -Infinity;
            for (const node of textNodes) {
                range.selectNodeContents(node);
                const box = range.getBoundingClientRect?.();
                if (!box?.width) continue;
                left = Math.min(left, box.left);
                right = Math.max(right, box.right);
            }
            if (right > left) rect = {left, right, width: right - left};
        }
        return rect?.width > 0 && rect.width < bounds.width * 0.78 &&
            rect.left - bounds.left > bounds.right - rect.right + 32;
    }

    let route = location.href;
    let readyAt = performance.now() + 2500;
    let busySince = null;
    let idleSince = null;
    let armed = false;

    let initialized = false;
    let seen = new WeakSet();
    let lastSeenElement = null;
    let lastNotifiedText = null;
    let lastSubmitted = null;
    const pendingIncoming = new Map();

    const advance = (element) => {
        if (element && isAfter(lastSeenElement, element)) lastSeenElement = element;
    };
    const isEcho = (text, now) =>
        lastSubmitted?.text === text && now - lastSubmitted.at < 10000;
    const notify = (text) => {
        lastNotifiedText = text;
        handler.postMessage(JSON.stringify({
            kind: "turn_completed",
            title: null,
            body: snippet(lastNotifiedText),
        }));
    };

    function rememberSubmission(event) {
        if (route !== location.href) return;
        const container = messageContainer();
        const main = container?.closest?.("main") ?? container;
        if (!main) return;
        let editor;
        if (event.type === "keydown") {
            if (event.key !== "Enter" || event.shiftKey || event.isComposing) return;
            editor = event.target?.closest?.(editorSelector);
        } else {
            const button = event.target?.closest?.(submitSelector);
            if (!button || !main.contains?.(button)) return;
            const scope = button.closest?.("form") ?? main;
            editor = Array.from(scope.querySelectorAll?.(editorSelector) ?? []).find(visible);
        }
        if (!editor || !main.contains?.(editor) || !visible(editor)) return;
        const text = normalize(editor.value ?? editor.innerText ?? "");
        if (text) lastSubmitted = {text, at: performance.now()};
    }
    document.addEventListener?.("keydown", rememberSubmission, {capture: true, passive: true});
    document.addEventListener?.("click", rememberSubmission, {capture: true, passive: true});

    function sample(records) {
        const now = performance.now();
        if (route !== location.href) {
            route = location.href;
            readyAt = now + 2500;
            busySince = null;
            idleSince = null;
            armed = false;
            initialized = false;
            seen = new WeakSet();
            lastSeenElement = null;
            lastNotifiedText = null;
            lastSubmitted = null;
            pendingIncoming.clear();
        }
        if (now < readyAt) return false;
        if (lastSubmitted && now - lastSubmitted.at >= 10000) lastSubmitted = null;

        const busy = Array.from(document.querySelectorAll(busySelector)).some(visible);
        const container = messageContainer();
        let latestIncoming = null;
        if (container) {
            const semantic = (selector) => Array.from(container.querySelectorAll?.(selector) ?? [])
                .filter((element) => isBubble(element, container) && !element.parentElement?.closest?.(selector));
            const incoming = semantic(incomingSelector).filter((element) => !element.closest?.(outgoingSelector));
            const outgoing = semantic(outgoingSelector);
            const bounds = container.getBoundingClientRect?.();
            latestIncoming = incoming.at(-1) ?? null;

            if (!initialized) {
                const lastBaselineElement = incoming.length
                    ? [...incoming, ...outgoing].reduce((last, element) => isAfter(last, element) ? element : last, null)
                    : lastBubble(container);
                lastSeenElement = lastBaselineElement;
                lastNotifiedText = lastBaselineElement ? messageText(lastBaselineElement) : latestReply();
                seen = new WeakSet(container.querySelectorAll?.("*") ?? []);
                initialized = true;
            } else {
                const candidates = new Set([...incoming, ...outgoing]);
                if (!incoming.length) {
                    for (const record of records) {
                        for (const node of record.addedNodes ?? []) {
                            if (node.nodeType === 1) candidates.add(node);
                        }
                        // 兼顾气泡先挂载空壳、稍后才填入正文的情况。
                        if (record.type === "childList") candidates.add(record.target);
                        if (record.type === "characterData") candidates.add(record.target.parentElement);
                    }
                }
                const ordered = [...candidates].filter((element) =>
                    element?.nodeType === 1 && !seen.has(element) && isBubble(element, container) &&
                    isAfter(lastSeenElement, element)).sort((a, b) =>
                    (a.compareDocumentPosition?.(b) & following) !== 0 ? -1 : 1);
                for (const element of ordered) {
                    if (!isAfter(lastSeenElement, element) ||
                        [...pendingIncoming.keys()].some((pending) => pending.contains?.(element) || element.contains?.(pending))) {
                        continue;
                    }
                    const textNodes = [];
                    const text = messageText(element, textNodes);
                    if (!text || onlyTimestamp.test(text)) continue;
                    seen.add(element);
                    if (element.closest?.(outgoingSelector) || isEcho(text, now) ||
                        (!incoming.length && rightAligned(element, container, bounds, textNodes))) {
                        advance(element);
                        continue;
                    }
                    pendingIncoming.set(element, {element, text, lastChangedAt: now});
                }
            }
        }

        for (const pending of pendingIncoming.values()) {
            const {element} = pending;
            if (!container || !isBubble(element, container)) {
                pendingIncoming.delete(element);
                continue;
            }
            const text = messageText(element);
            if (text !== pending.text) {
                pending.text = text;
                pending.lastChangedAt = now;
            }
        }

        if (busy) {
            busySince ??= now;
            idleSince = null;
            armed ||= now - busySince >= 1000;
        } else {
            if (busySince !== null) {
                armed ||= now - busySince >= 1000;
                busySince = null;
            }
            if (armed) {
                idleSince ??= now;
                if (now - idleSince >= 1500) {
                    armed = false;
                    idleSince = null;
                    let incomingText = null;
                    for (const {element, text} of pendingIncoming.values()) {
                        advance(element);
                        incomingText = text;
                    }
                    if (latestIncoming) {
                        seen.add(latestIncoming);
                        advance(latestIncoming);
                    }
                    pendingIncoming.clear();
                    notify(latestReply() ?? incomingText);
                }
            } else {
                for (const {element, text, lastChangedAt} of pendingIncoming.values()) {
                    if (now - lastChangedAt < 1000) continue;
                    pendingIncoming.delete(element);
                    advance(element);
                    if (text && !onlyTimestamp.test(text) && !isEcho(text, now)) notify(text);
                }
            }
        }

        return busy;
    }

    // 共用一个定时器，DOM 变更可以提前唤醒空闲轮询，并保留几何兜底需要的原始记录。
    let timer = null;
    let scheduledAt = Infinity;
    let records = [];
    function runSample() {
        const batch = records;
        records = [];
        const busy = sample(batch);
        const now = performance.now();
        schedule(busy || armed || pendingIncoming.size > 0 || now < readyAt ? 250 : 1500);
    }

    function schedule(delay) {
        const at = performance.now() + delay;
        if (at >= scheduledAt) return;
        if (timer !== null) clearTimeout(timer);
        scheduledAt = at;
        timer = setTimeout(() => {
            timer = null;
            scheduledAt = Infinity;
            runSample();
        }, delay);
    }

    new MutationObserver((batch) => {
        for (const record of batch) records.push(record);
        // 容器刚挂载时立即区分首屏历史与下一次变更送来的新消息。
        if (!initialized || route !== location.href) runSample();
        else schedule(150);
    }).observe(document.documentElement, {
        subtree: true,
        childList: true,
        characterData: true,
        attributes: true,
    });
    const wake = () => schedule(0);
    window.addEventListener?.("popstate", wake);
    window.addEventListener?.("hashchange", wake);
    schedule(250);
})
