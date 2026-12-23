// Turns the visible page into Markdown. Returns {title, url, text}.
(() => {
  const skipped = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE', 'SVG', 'IFRAME', 'CANVAS']);
  const children = (node) => [...(node.shadowRoot ?? node).childNodes].map(read).join('');
  const line = (text) => text.replace(/\s+/g, ' ').trim();

  const table = (node) => {
    const rows = [...node.rows].map((row) =>
      [...row.cells].map((cell) => line(children(cell)).replaceAll('|', '\\|')));
    if (!rows.length) return '';
    rows.splice(1, 0, rows[0].map(() => '---'));
    return '\n\n' + rows.map((cells) => `| ${cells.join(' | ')} |`).join('\n') + '\n\n';
  };

  const read = (node) => {
    if (node.nodeType === Node.TEXT_NODE) return node.data.replace(/\s+/g, ' ');
    if (node.nodeType !== Node.ELEMENT_NODE) return '';
    const tag = node.tagName.toUpperCase();
    if (skipped.has(tag)) return '';
    const style = getComputedStyle(node);
    if (style.display !== 'contents' && !node.checkVisibility({visibilityProperty: true})) {
      // A visible child of an invisible element is rare enough to lose.
      return '';
    }
    switch (tag) {
      case 'BR': return '\n';
      case 'HR': return '\n\n---\n\n';
      case 'IMG': return node.alt ? `[image: ${line(node.alt)}]` : '';
      case 'PRE': return '\n\n```\n' + node.innerText.trimEnd() + '\n```\n\n';
      case 'CODE': return '`' + node.innerText + '`';
      case 'TABLE': return table(node);
      case 'SELECT': return `[choice: ${line(node.selectedOptions[0]?.text ?? '')}]`;
      case 'TEXTAREA':
      case 'INPUT': {
        if (node.type === 'hidden' || node.type === 'password') return '';
        const name = node.getAttribute('aria-label') || node.placeholder || node.name || node.type;
        const value = ['checkbox', 'radio'].includes(node.type) ? node.checked : node.value;
        return `[field ${line(name)}: ${line(String(value))}]`;
      }
      case 'BUTTON': return `[button: ${line(children(node))}]`;
      case 'A': {
        const text = line(children(node));
        const useful = /^(https?|mailto):/.test(node.href);
        return text && useful ? `[${text}](${node.href})` : text;
      }
      case 'LI': {
        const list = node.parentElement;
        const mark = list?.tagName === 'OL' ? `${[...list.children].indexOf(node) + 1}. ` : '- ';
        return '\n' + mark + children(node).trim().replace(/\n+/g, '\n  ');
      }
    }
    const inner = children(node);
    if (/^H[1-6]$/.test(tag)) {
      return line(inner) ? `\n\n${'#'.repeat(+tag[1])} ${line(inner)}\n\n` : '';
    }
    if (['P', 'UL', 'OL', 'BLOCKQUOTE', 'SECTION', 'ARTICLE'].includes(tag)) {
      return `\n\n${inner}\n\n`;
    }
    return /^(inline|contents)/.test(style.display) ? inner : `\n${inner}\n`;
  };

  const text = document.body ? read(document.body) : '';
  return {
    title: document.title,
    url: location.href,
    // Inside code blocks spaces matter, everywhere else they do not.
    text: text.split('```').map((part, i) => (i % 2 ? part
      : part.replace(/[ \t]+\n/g, '\n').replace(/\n (?=\S)/g, '\n').replace(/\n{3,}/g, '\n\n')))
      .join('```').trim(),
  };
})()
