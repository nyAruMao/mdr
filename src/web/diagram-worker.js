"use strict";

// The classic bundle contains every diagram type. No runtime CDN or DOM.
importScripts("mermaid.min.js");
mermaid.initialize({startOnLoad: false, securityLevel: "strict"});

self.onmessage = async ({data: {source, theme}}) => {
  try {
    const {svg} = await mermaid.render("diagram", source, {config: {theme}});
    self.postMessage(svg);
  } catch {
    self.postMessage(null);
  }
};
