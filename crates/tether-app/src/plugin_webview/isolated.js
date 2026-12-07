const post = window.webkit.messageHandlers.tetherPluginExternalLink.postMessage.bind(
    window.webkit.messageHandlers.tetherPluginExternalLink,
);
function openLink(event) {
    if (!event.isTrusted || event.defaultPrevented || event.button < 0 || event.button > 1) return;
    const link = event.composedPath().find(node => node instanceof HTMLAnchorElement);
    if (!link || !["http:", "https:", "mailto:"].includes(link.protocol)) return;
    event.preventDefault();
    post(JSON.stringify({ generation, url: link.href }));
}
window.addEventListener("click", openLink);
window.addEventListener("auxclick", openLink);

// 原生网络白名单在节点插入当下生效，这里移除 DOM 中的外部提示。
function removeNetworkHint(link) {
    if (link.localName === "link" && link.href && !link.href.startsWith("tether-plugin:") &&
        Array.from(link.relList).some(rel => ["preconnect", "dns-prefetch", "prefetch", "prerender"].includes(rel.toLowerCase()))) {
        link.remove();
    }
}
new MutationObserver(records => {
    for (const record of records) {
        if (record.type === "attributes") removeNetworkHint(record.target);
        for (const node of record.addedNodes) {
            if (node.nodeType !== Node.ELEMENT_NODE) continue;
            removeNetworkHint(node);
            node.querySelectorAll("link[rel]").forEach(removeNetworkHint);
        }
    }
}).observe(document, { subtree: true, childList: true, attributes: true, attributeFilter: ["rel", "href"] });
