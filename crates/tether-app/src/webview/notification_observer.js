((expectedOrigin, rule) => {
    if (location.origin !== expectedOrigin || globalThis.__tetherNotificationObserver) return;
    const handler = window.webkit?.messageHandlers?.tetherNotify;
    if (!handler || !document.documentElement) return;
    globalThis.__tetherNotificationObserver = true;

    // 保留描述符的优先级，兼容属性值使用不同引号的等价选择器。
    const unique = (selectors) => {
        const keys = new Set();
        return selectors.filter((selector) => {
            const key = selector.replace(/='([\w-]+)'/g, '="$1"');
            if (keys.has(key)) return false;
            keys.add(key);
            return true;
        });
    };
    const busySelector = unique([
        'button[data-testid*="stop" i]',
        'button[aria-label*="Stop" i]',
        'button[aria-label*="停止"]',
        '[aria-busy="true"][role="log"]',
        '[data-streaming="true"]',
        '[data-is-streaming="true"]',
        ...(rule?.busySelectors ?? []),
    ]).join(", ");
    const replySelectors = unique([
        ...(rule?.latestMessageSelectors ?? []),
        '[data-message-author-role="assistant"]',
        '[data-role="assistant"]',
        'main article',
        'main [role="log"]',
    ]);
    const authorSelector = (role) => [
        `[data-message-author-role="${role}"]`,
        `[data-role="${role}"]`,
        `[data-author-role="${role}"]`,
        `[data-sender="${role}"]`,
    ];
    const incomingSelector = unique([...(rule?.incomingMessageSelectors ?? []), ...authorSelector("assistant")]).join(", ");
    const outgoingSelector = unique([...(rule?.outgoingMessageSelectors ?? []), ...authorSelector("user")]).join(", ");
    const containerSelectors = unique([...(rule?.messageContainerSelectors ?? []), 'main [role="log"]', "main"]);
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
    const semantic = incomingSelector + ", " + outgoingSelector;
    const messageSelector = semantic + ", " + rowSelector;
    const blockSelector = "article, blockquote, br, div, h1, h2, h3, h4, h5, h6, li, p, pre, section, tr";
    const onlyTimestamp = /^(?:(?:上午|下午|凌晨|中午|晚上)\s*)?\d{1,2}:\d{2}(?::\d{2})?(?:\s*[ap]m)?$|^(?:刚刚|昨天|[.…\s]+)$/i;
    const normalize = (text) => text.replace(/\s+/g, " ").trim();
    const snippet = (text) => text ? Array.from(text).slice(0, 120).join("") : null;
    const styleOf = (element) => typeof getComputedStyle === "function" ? getComputedStyle(element) : null;
    let visibilityCache = null;
    const visible = (element) => {
        if (visibilityCache?.has(element)) return visibilityCache.get(element);
        let result;
        if (element.hasAttribute?.("data-tether-page-hidden")) {
            result = false;
        } else if (element.getClientRects && !element.getClientRects().length) {
            result = false;
        } else {
            const style = styleOf(element);
            result = style?.display !== "none" && style?.visibility !== "hidden" &&
                style?.visibility !== "collapse" && style?.opacity !== "0";
        }
        visibilityCache?.set(element, result);
        return result;
    };
    let container = null;
    const allContainers = containerSelectors.join(", ");
    let preferred = allContainers;
    let activeSelector = null;
    const hiddenContainers = new Set();
    let styleObserver = null;
    let hiddenStyleObserved = new Set();
    const usable = (element) => element.isConnected !== false &&
        !element.closest?.(excludedSelector) && visible(element);
    function syncHiddenStyleObserver() {
        if (!hiddenContainers.size) {
            styleObserver?.disconnect?.();
            hiddenStyleObserved.clear();
            return;
        }
        if (hiddenStyleObserved.size === hiddenContainers.size) {
            let same = true;
            for (const element of hiddenContainers) {
                if (!hiddenStyleObserved.has(element)) {
                    same = false;
                    break;
                }
            }
            if (same) return;
        }
        if (!styleObserver) styleObserver = new MutationObserver(handleMutations);
        styleObserver.disconnect?.();
        hiddenStyleObserved = new Set(hiddenContainers);
        for (const element of hiddenStyleObserved) {
            styleObserver.observe(element, {attributes: true, attributeFilter: ["style"]});
        }
    }
    function messageContainer(refresh = false) {
        if (!refresh && container && container.matches(activeSelector) && usable(container)) return container;
        hiddenContainers.clear();
        for (const selector of containerSelectors) {
            for (const element of document.querySelectorAll(selector)) {
                if (usable(element)) {
                    syncHiddenStyleObserver();
                    return element;
                }
                hiddenContainers.add(element);
            }
        }
        syncHiddenStyleObserver();
        return null;
    }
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

    let latestIncoming = null;
    const added = new Set();
    const changed = new Set();
    let seen = new WeakSet();
    let lastSeenElement = null;
    let lastSubmitted = null;
    const pendingIncoming = new Map();

    const advance = (element) => {
        if (element && isAfter(lastSeenElement, element)) lastSeenElement = element;
    };
    const isEcho = (text, now) =>
        lastSubmitted?.text === text && now - lastSubmitted.at < 10000;
    const notify = (text) => {
        handler.postMessage(JSON.stringify({
            kind: "turn_completed",
            title: null,
            body: snippet(text),
        }));
    };

    function rememberSubmission(event) {
        if (route !== location.href) return;
        let editor, button;
        if (event.type === "keydown") {
            if (event.key !== "Enter" || event.shiftKey || event.isComposing) return;
            editor = event.target?.closest?.(editorSelector);
            if (!editor) return;
        } else {
            button = event.target?.closest?.(submitSelector);
            if (!button) return;
        }
        const current = messageContainer();
        const main = current?.closest?.("main") ?? current;
        if (!main) return;
        if (button) {
            if (!main.contains?.(button)) return;
            const scope = button.closest?.("form") ?? main;
            editor = Array.from(scope.querySelectorAll?.(editorSelector) ?? []).find(visible);
        }
        if (!editor || !main.contains?.(editor) || !visible(editor)) return;
        const text = normalize(editor.value ?? editor.innerText ?? "");
        if (text) lastSubmitted = {text, at: performance.now()};
    }
    document.addEventListener?.("keydown", rememberSubmission, {capture: true, passive: true});
    document.addEventListener?.("click", rememberSubmission, {capture: true, passive: true});

    function sample(refresh) {
        const now = performance.now();
        if (route !== location.href) {
            route = location.href;
            readyAt = now + 2500;
            busySince = null;
            idleSince = null;
            armed = false;
            container = null;
            preferred = allContainers;
            hiddenContainers.clear();
            latestIncoming = null;
            seen = new WeakSet();
            lastSeenElement = null;
            lastSubmitted = null;
            pendingIncoming.clear();
        }
        if (now < readyAt) return false;
        if (lastSubmitted && now - lastSubmitted.at >= 10000) lastSubmitted = null;

        const previousCache = visibilityCache;
        visibilityCache = typeof WeakMap === "function" ? new WeakMap() : null;
        try {
        const busy = Array.from(document.querySelectorAll(busySelector)).some(visible);
        const current = messageContainer(refresh);
        if (current && (refresh || current !== container)) {
            const priority = containerSelectors.findIndex((selector) => current.matches(selector));
            activeSelector = containerSelectors[priority];
            preferred = containerSelectors.slice(0, priority).join(", ");
        }
        if (current !== container || (lastSeenElement && !current?.contains(lastSeenElement))) {
            // 同一路由也可能重建消息区。断连的顺序锚点不能再用于比较新旧消息。
            container = current;
            if (!container) preferred = allContainers;
            latestIncoming = lastSeenElement = null;
            pendingIncoming.clear();
            if (container) {
                for (const element of container.querySelectorAll(semantic)) {
                    if (!isBubble(element, container)) continue;
                    if (element.matches(incomingSelector) && !element.closest(outgoingSelector) &&
                        !element.parentElement?.closest(incomingSelector)) latestIncoming = element;
                    if (isAfter(lastSeenElement, element)) lastSeenElement = element;
                }
                if (!latestIncoming) lastSeenElement = lastBubble(container);
                seen = new WeakSet(container.querySelectorAll("*"));
            }
        } else if (container && (added.size || changed.size)) {
            const candidates = new Set();
            if (latestIncoming && !container.contains(latestIncoming)) latestIncoming = null;
            // 只展开新增的子树。文本补全时向上找消息，避免重扫承载历史的父节点。
            for (const root of added) {
                if (!container.contains(root)) continue;
                for (const element of root.querySelectorAll(messageSelector)) candidates.add(element);
                changed.add(root);
            }
            for (const element of changed) {
                if (element === container || !container.contains(element)) continue;
                const message = element.closest(semantic) ?? element.closest(rowSelector) ?? element;
                if (message !== container && container.contains(message)) candidates.add(message);
            }
            const ordered = [...candidates].filter((element) =>
                !seen.has(element) && isAfter(lastSeenElement, element) && isBubble(element, container))
                .sort((a, b) => (a.compareDocumentPosition(b) & following) !== 0 ? -1 : 1);
            for (const element of ordered) {
                if (element.matches(incomingSelector) && !element.closest(outgoingSelector) &&
                    !element.parentElement?.closest(incomingSelector)) latestIncoming = element;
            }
            let bounds;
            for (const element of ordered) {
                if (!isAfter(lastSeenElement, element) ||
                    [...pendingIncoming.keys()].some((pending) => pending.contains(element) || element.contains(pending))) {
                    continue;
                }
                const outgoing = element.closest(outgoingSelector);
                if (latestIncoming && !outgoing && !element.matches(incomingSelector)) continue;
                if (!latestIncoming && element.querySelector(messageSelector)) continue;
                const textNodes = [];
                const text = messageText(element, textNodes);
                if (!text || onlyTimestamp.test(text)) continue;
                seen.add(element);
                if (outgoing || isEcho(text, now) ||
                    (!latestIncoming && rightAligned(element, container, bounds ??= container.getBoundingClientRect(), textNodes))) {
                    advance(element);
                    continue;
                }
                pendingIncoming.set(element, {element, text, lastChangedAt: now});
            }
        }

        for (const pending of pendingIncoming.values()) {
            const {element} = pending;
            if (!container || !isBubble(element, container) || element.closest(outgoingSelector)) {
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
        } finally {
            visibilityCache = previousCache;
        }
    }

    // 共用一个定时器，预热期间只等待基线时间，不采集历史变更。
    let timer = null;
    let scheduledAt = Infinity;
    function runSample(refresh = false) {
        const busy = sample(refresh);
        added.clear();
        changed.clear();
        const remaining = readyAt - performance.now();
        schedule(remaining > 0 ? remaining : busy || armed || pendingIncoming.size > 0 ? 250 : 1500);
    }

    function schedule(delay) {
        const at = performance.now() + delay;
        if (at >= scheduledAt) return;
        if (timer !== null) clearTimeout(timer);
        scheduledAt = at;
        timer = setTimeout(() => {
            timer = null;
            scheduledAt = Infinity;
            const remaining = readyAt - performance.now();
            if (remaining > 0 && route === location.href) schedule(remaining);
            else runSample();
        }, delay);
    }

    // 兼顾描述符声明的角色、容器及生成状态属性。
    // 不在全文档子树上监听高频 style 属性，仅对已发现的隐藏容器单独监听 style 显露。
    const attributes = new Set(["class", "id", "hidden", "aria-hidden", "open", "data-tether-page-hidden"]);
    for (const selector of [allContainers, messageSelector, busySelector]) {
        for (const match of selector.matchAll(/\[([\w-]+)/g)) attributes.add(match[1]);
    }
    const observeStyle = attributes.has("style");
    function handleMutations(batch) {
        if (route !== location.href) return runSample();
        if (performance.now() < readyAt) return;
        const detached = container && (container.isConnected === false ||
            (lastSeenElement && !container.contains(lastSeenElement)));
        const selector = detached ? allContainers : preferred;
        let refresh = detached;
        const previousCache = visibilityCache;
        visibilityCache = typeof WeakMap === "function" ? new WeakMap() : null;
        try {
        for (const record of batch) {
            const target = record.target;
            if (record.type === "childList") {
                for (const node of record.addedNodes) {
                    if (node.nodeType !== 1) continue;
                    if (!refresh && selector && (node.matches(selector) || node.querySelector(selector))) refresh = true;
                    if (container?.contains(node)) added.add(node);
                }
                if (container?.contains(target) && record.addedNodes.length) changed.add(target);
            } else if (record.type === "characterData") {
                if (container?.contains(target.parentElement)) changed.add(target.parentElement);
            } else if (record.attributeName === "style" || attributes.has(record.attributeName)) {
                if (!refresh) {
                    if (selector && target.matches(selector) && !hiddenContainers.has(target) &&
                        usable(target)) {
                        refresh = true;
                    } else if (hiddenContainers.size) {
                        let hiddenChanged = false;
                        for (const hidden of hiddenContainers) {
                            if (hidden.isConnected === false) {
                                hiddenContainers.delete(hidden);
                                hiddenChanged = true;
                            } else if (target.contains(hidden) && usable(hidden)) {
                                refresh = true;
                                break;
                            }
                        }
                        if (hiddenChanged) syncHiddenStyleObserver();
                    }
                }
                if ((observeStyle || record.attributeName !== "style") &&
                    container?.contains(target) && target.matches(messageSelector)) {
                    changed.add(target);
                }
            }
        }
        } finally {
            visibilityCache = previousCache;
        }
        // 挂载、显露或升级为更优先的容器时，必须在下一批新回复前建立历史基线。
        if (refresh) runSample(true);
        else schedule(150);
    }
    new MutationObserver(handleMutations).observe(document.documentElement, {
        subtree: true,
        childList: true,
        characterData: true,
        attributes: true,
        attributeFilter: [...attributes],
    });
    const wake = () => schedule(0);
    window.addEventListener?.("popstate", wake);
    window.addEventListener?.("hashchange", wake);
    schedule(250);
})
