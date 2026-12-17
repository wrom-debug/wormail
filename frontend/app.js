'use strict';

// ---------------------------------------------------------------- 工具

const state = {
  accounts: [],
  folders: {},          // accountId -> Folder[]
  currentAccountId: null,
  currentFolderId: null,
  currentMessageId: null,
  page: 1,
  pageSize: 50,
  total: 0,
  search: '',
  scope: (() => {
    try { return localStorage.getItem('wormail.searchScope') || 'folder'; }
    catch (_) { return 'folder'; }
  })(),
  collapsedGroups: new Set(),
  folderAction: null,
  accountEdit: null,
  importTaskId: null,
  pendingFiles: [],
  taskTimer: null,
  contacts: [],
  contactGroups: [],
  activeGroup: 'all',
  contactEdit: null,
  groupEdit: null,
  auth: { enabled: false, authenticated: false, bind: '', loopback: true, cookie_secure: false, share_url: '' },
  // 读信时是否展开「收件人 / 抄送 / 时间 / 大小」等详情（默认收起，给正文留空间）
  showMailDetails: localStorage.getItem('mail-details') === '1',
  mobileView: 'accounts',
  currentDetail: null,
  // 是否允许加载邮件里的外部图片（默认关闭，防追踪像素）
  loadImages: (() => {
    try { return localStorage.getItem('wormail.loadImages') === '1'; } catch (_) { return false; }
  })(),
};

function setLoadImages(value) {
  state.loadImages = Boolean(value);
  try { localStorage.setItem('wormail.loadImages', state.loadImages ? '1' : '0'); } catch (_) { /* 忽略 */ }
}

function isMobileLayout() {
  return window.matchMedia('(max-width: 900px)').matches;
}

function setMobileView(view) {
  state.mobileView = view;
  $('main-layout').dataset.mobileView = view;
  // 已经在账户栏时不需要汉堡按钮
  const menuButton = $('mobile-menu');
  if (menuButton) menuButton.hidden = view === 'accounts';
  if (view === 'reader') hideSuggest();
}

function currentFolderName() {
  const folders = state.folders[state.currentAccountId] || [];
  const folder = folders.find((item) => item.id === state.currentFolderId);
  return folder ? folder.name : '';
}

function refreshMobileTitle() {
  const title = $('mobile-folder-title');
  if (title) title.textContent = currentFolderName();
}

async function api(path, options = {}) {
  const headers = { 'Content-Type': 'application/json', ...(options.headers || {}) };
  const res = await fetch(path, { ...options, headers });
  if (res.status === 401) {
    location.replace('/login');
    throw new Error('未登录');
  }
  if (!res.ok) {
    let message = res.statusText;
    try {
      const data = await res.json();
      if (data && data.error) message = data.error;
    } catch (_) { /* 非 JSON 错误体 */ }
    throw new Error(message);
  }
  const type = res.headers.get('content-type') || '';
  return type.includes('application/json') ? res.json() : res.text();
}

// 图标来自 Lucide（MIT），内联 SVG，无需联网
const ICON_PATHS = {
  inbox: '<path d="M22 12h-6l-2 3h-4l-2-3H2"/><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/>',
  drafts: '<path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z"/><path d="M14 3v6h6"/>',
  sent: '<path d="m22 2-7 20-4-9-9-4z"/><path d="M22 2 11 13"/>',
  trash: '<path d="M3 6h18"/><path d="M8 6V4h8v2"/><path d="M19 6l-1 14H6L5 6"/><path d="M10 11v6M14 11v6"/>',
  junk: '<path d="M4 4h16v16H4z"/><path d="m4 4 16 16M20 4 4 20"/>',
  folder: '<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>',
  key: '<path d="M2.6 17.4A2 2 0 0 0 2 18.8V21a1 1 0 0 0 1 1h3a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h1a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h.2a2 2 0 0 0 1.4-.6l.8-.8a6.5 6.5 0 1 0-4-4z"/><circle cx="16.5" cy="7.5" r=".6" fill="currentColor"/>',
  alert: '<path d="m21.7 18-8-14a2 2 0 0 0-3.5 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.7-3"/><path d="M12 9v4"/><path d="M12 17h.01"/>',
};

const FOLDER_ICON_BY_TYPE = { inbox: 'inbox', drafts: 'drafts', sent: 'sent', trash: 'trash', junk: 'junk' };

function iconSvg(name, className = 'folder-icon') {
  const span = document.createElement('span');
  span.className = className;
  const body = ICON_PATHS[name] || ICON_PATHS.folder;
  span.innerHTML = `<svg viewBox="0 0 24 24" width="100%" height="100%" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">${body}</svg>`;
  return span;
}

function folderIcon(folder) {
  return iconSvg(FOLDER_ICON_BY_TYPE[folder.type] || 'folder');
}

function $(id) { return document.getElementById(id); }

function el(tag, props = {}, children = []) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (key === 'class') node.className = value;
    else if (key === 'text') node.textContent = value;
    else if (key === 'dataset') Object.assign(node.dataset, value);
    else if (key.startsWith('on')) node.addEventListener(key.slice(2), value);
    else if (value !== null && value !== undefined) node.setAttribute(key, value);
  }
  for (const child of [].concat(children)) {
    if (child == null) continue;
    node.append(child.nodeType ? child : document.createTextNode(String(child)));
  }
  return node;
}

try {
  state.collapsedAccounts = new Set(
    JSON.parse(localStorage.getItem('wormail.collapsedAccounts') || '[]'),
  );
} catch (_) {
  state.collapsedAccounts = new Set();
}

function toggleAccount(accountId) {
  if (state.collapsedAccounts.has(accountId)) state.collapsedAccounts.delete(accountId);
  else state.collapsedAccounts.add(accountId);
  try {
    localStorage.setItem('wormail.collapsedAccounts', JSON.stringify([...state.collapsedAccounts]));
  } catch (_) { /* 忽略存储失败 */ }
  renderSidebar();
}

let toastTimer = null;
function toast(message, isError = false, durationMs = 0) {
  const box = $('toast');
  box.textContent = message;
  box.className = 'toast' + (isError ? ' error' : '');
  box.hidden = false;
  clearTimeout(toastTimer);
  const duration = durationMs || (isError ? 6000 : 3200);
  toastTimer = setTimeout(() => { box.hidden = true; }, duration);
}

function fmtDate(unix) {
  if (!unix) return '—';
  const d = new Date(unix * 1000);
  const now = new Date();
  const sameDay = d.toDateString() === now.toDateString();
  const pad = (n) => String(n).padStart(2, '0');
  if (sameDay) return `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  if (d.getFullYear() === now.getFullYear()) return `${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

function fmtFullDate(unix) {
  if (!unix) return '';
  const d = new Date(unix * 1000);
  const pad = (n) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function fmtSize(bytes) {
  if (bytes == null) return '';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

// ---------------------------------------------------------------- 弹窗

function openModal(id) { $(id).hidden = false; }
function closeModal(id) {
  $(id).hidden = true;
  if (id === 'modal-import') stopTaskPolling();
  if (id === 'modal-preview') $('preview-body').replaceChildren();
}

document.addEventListener('click', (event) => {
  const closer = event.target.closest('[data-close]');
  if (closer) closeModal(closer.dataset.close);
  for (const backdrop of document.querySelectorAll('.modal-backdrop')) {
    if (event.target !== backdrop) continue;
    // 用户编辑/新建表单必须点「取消」或「确认」才关闭，避免误触丢失输入
    if (backdrop.id === 'modal-account') continue;
    if (backdrop.id === 'modal-contact') continue;
    if (backdrop.id === 'modal-group') continue;
    if (backdrop.id === 'modal-password') continue;
    closeModal(backdrop.id);
  }
});

// ---------------------------------------------------------------- 账户 / 文件夹

async function loadAccounts() {
  state.accounts = await api('/api/accounts');
  state.folders = {};
  for (const account of state.accounts) {
    state.folders[account.id] = await api(`/api/accounts/${account.id}/folders`);
  }
  renderSidebar();
  ensureSelection();
}

function ensureSelection() {
  const exists = state.accounts.some(
    (a) => a.id === state.currentAccountId && (state.folders[a.id] || []).some((f) => f.id === state.currentFolderId)
  );
  if (exists) return;
  for (const account of state.accounts) {
    const folders = state.folders[account.id] || [];
    const inbox = folders.find((f) => f.type === 'inbox') || folders[0];
    if (inbox) {
      selectFolder(account.id, inbox.id);
      return;
    }
  }
  state.currentAccountId = null;
  state.currentFolderId = null;
  renderList();
  renderReader(null);
}

const SYSTEM_FOLDER_TYPES = new Set(['inbox', 'drafts', 'sent', 'trash', 'junk']);
function isSystemFolder(folder) { return SYSTEM_FOLDER_TYPES.has(folder.type); }

const SYSTEM_FOLDER_RANK = { inbox: 0, drafts: 1, sent: 2, trash: 3, junk: 4 };

function folderRank(folder) {
  return Object.prototype.hasOwnProperty.call(SYSTEM_FOLDER_RANK, folder.type)
    ? SYSTEM_FOLDER_RANK[folder.type]
    : 99;
}

function sortedFolders(accountId) {
  return (state.folders[accountId] || [])
    .slice()
    .sort((a, b) => (folderRank(a) - folderRank(b))
      || (a.sort_order - b.sort_order)
      || (a.id - b.id));
}

function childFolders(accountId, parentId) {
  return sortedFolders(accountId).filter((folder) => (folder.parent_id ?? null) === parentId);
}

function renderSidebar() {
  const sidebar = $('sidebar-content');
  sidebar.replaceChildren();
  updateTitleUnread();

  if (!state.accounts.length) {
    sidebar.append(el('div', { class: 'sidebar-empty' }, '还没有账户，点击右上角「新建账户」开始。'));
    return;
  }

  for (const account of state.accounts) {
    const collapsed = state.collapsedAccounts.has(account.id);
    const needsPassword = !account.has_password && account.protocol !== 'local';
    const block = el('div', { class: 'account' });
    block.append(el('div', { class: 'account-head' }, [
      el('button', {
        class: 'account-toggle',
        title: collapsed ? '展开文件夹' : '折叠文件夹',
        onclick: (event) => { event.stopPropagation(); toggleAccount(account.id); },
      }, collapsed ? '▸' : '▾'),
      needsPassword
        ? el('span', {
            class: 'key-alert',
            title: '该账户没有可用密码，请点此重新填写',
            onclick: (event) => { event.stopPropagation(); openAccountForm(account); },
          }, iconSvg('key', 'key-alert-icon'))
        : (account.last_error
          ? el('span', {
              class: 'key-alert',
              title: `最近连接失败（${fmtFullDate(account.last_error_at) || '时间未知'}）：${account.last_error}\n点击重新测试连接`,
              onclick: (event) => { event.stopPropagation(); testAccount(account); },
            }, iconSvg('alert', 'key-alert-icon'))
          : null),
      el('div', {
        class: 'account-email',
        title: `${account.email_address}${account.protocol ? ' · ' + account.protocol : ''}`,
      }, account.display_name || account.email_address),
      el('div', { class: 'account-tools' }, [
        (account.protocol === 'pop3' || account.protocol === 'imap')
          ? el('button', {
              class: 'ghost', title: '收取邮件（POP3 / IMAP）', text: '⭳',
              onclick: (event) => { event.stopPropagation(); syncAccount(account); },
            })
          : null,
        el('button', {
          class: 'ghost', title: '新建文件夹', text: '＋',
          onclick: (event) => { event.stopPropagation(); openFolderDialog('create', account, null); },
        }),
        el('button', {
          class: 'ghost', title: '删除账户', text: '🗑',
          onclick: (event) => { event.stopPropagation(); deleteAccount(account); },
        }),
      ]),
    ]));

    const tree = el('div', { class: 'folder-tree' });
    if (collapsed) {
      tree.hidden = true;
    } else {
      renderFolderTree(tree, account, null, 0);
      if (!childFolders(account.id, null).length) {
        tree.append(el('div', { class: 'sidebar-empty' }, '（无文件夹）'));
      }
    }
    block.append(tree);
    sidebar.append(block);
  }
}

function renderFolderTree(container, account, parentId, depth) {
  for (const folder of childFolders(account.id, parentId)) {
    const active = account.id === state.currentAccountId && folder.id === state.currentFolderId;
    const row = el('div', {
      class: 'folder' + (active ? ' active' : ''),
      style: `padding-left:${10 + depth * 14}px`,
      title: folder.name,
      onclick: () => selectFolder(account.id, folder.id),
      oncontextmenu: (event) => openFolderMenu(event, account, folder),
    }, [
      folderIcon(folder),
      el('div', { class: 'folder-name' }, folder.name),
      el('div', { class: 'folder-right' }, [
        el('span', {
          class: 'count-pill',
          title: `共 ${folder.total_count || 0} 封 · 已读 ${Math.max(0, (folder.total_count || 0) - (folder.unread_count || 0))} · 未读 ${folder.unread_count || 0}`,
        }, String(Math.max(0, (folder.total_count || 0) - (folder.unread_count || 0)))),
        el('span', {
          class: 'badge' + (folder.unread_count ? '' : ' zero'),
          title: `未读 ${folder.unread_count || 0} 封`,
        }, String(folder.unread_count || 0)),
        el('button', {
          class: 'ghost folder-more',
          title: '更多操作',
          onclick: (event) => { event.stopPropagation(); openFolderMenu(event, account, folder); },
        }, '⋯'),
      ]),
    ]);
    container.append(row);
    renderFolderTree(container, account, folder.id, depth + 1);
  }
}

async function selectFolder(accountId, folderId) {
  state.currentAccountId = accountId;
  state.currentFolderId = folderId;
  state.page = 1;
  state.currentMessageId = null;
  renderSidebar();
  renderReader(null);
  refreshMobileTitle();
  if (isMobileLayout()) setMobileView('list');
  await loadMessages();
}

async function deleteAccount(account) {
  if (!confirm(`删除账户 ${account.email_address}？其文件夹与邮件会一并删除。`)) return;
  try {
    await api(`/api/accounts/${account.id}`, { method: 'DELETE' });
    toast('账户已删除');
    await loadAccounts();
    renderAccountsModal();
  } catch (err) { toast(err.message, true); }
}

let folderMenu = null;

function closeFolderMenu() {
  if (folderMenu) {
    folderMenu.remove();
    folderMenu = null;
  }
}

function openFolderMenu(event, account, folder) {
  event.preventDefault();
  event.stopPropagation();
  closeFolderMenu();

  const system = isSystemFolder(folder);
  const menu = el('div', { class: 'context-menu' });
  const addItem = (label, action, options = {}) => {
    menu.append(el('button', {
      class: options.danger ? 'danger' : '',
      disabled: options.disabled ? '' : null,
      title: options.title || null,
      onclick: (event) => { event.stopPropagation(); closeFolderMenu(); action(); },
    }, label));
  };

  addItem('新建子文件夹', () => openFolderDialog('create', account, folder.id));
  addItem('重命名', () => openFolderDialog('rename', account, folder));
  addItem('全部标记已读', () => markFolderRead(folder));
  addItem('导出为压缩包…', () => exportFolderZip(folder));
  addItem('删除所有邮件', () => clearFolderMessages(folder), { danger: true });
  addItem('删除', () => removeFolder(folder), {
    danger: true,
    disabled: system,
    title: system ? '系统文件夹不能删除' : '',
  });

  document.body.append(menu);
  const rect = menu.getBoundingClientRect();
  menu.style.left = `${Math.max(6, Math.min(event.clientX, window.innerWidth - rect.width - 8))}px`;
  menu.style.top = `${Math.max(6, Math.min(event.clientY, window.innerHeight - rect.height - 8))}px`;
  folderMenu = menu;
}

document.addEventListener('click', () => closeFolderMenu());
document.addEventListener('keydown', (event) => { if (event.key === 'Escape') closeFolderMenu(); });

async function clearFolderMessages(folder) {
  try {
    const result = await api(`/api/folders/${folder.id}/messages`, { method: 'DELETE' });
    toast(result.permanent
      ? `已彻底删除「${folder.name}」中的 ${result.deleted} 封邮件（POP3 下次收取会重新下载）`
      : `已把「${folder.name}」中的 ${result.deleted} 封邮件移入废件箱`);
    state.currentMessageId = null;
    renderReader(null);
    await loadAccounts();
    await loadMessages();
  } catch (err) { toast(err.message, true); }
}

async function markFolderRead(folder) {
  try {
    const result = await api(`/api/folders/${folder.id}/read`, { method: 'PUT', body: '{}' });
    toast(`「${folder.name}」已全部标记为已读（${result.updated} 封）`);
    await loadAccounts();
    await loadMessages();
  } catch (err) { toast(err.message, true); }
}

async function removeFolder(folder) {
  if (isSystemFolder(folder)) {
    toast('系统文件夹不能删除', true);
    return;
  }
  try {
    await api(`/api/folders/${folder.id}?mode=cascade`, { method: 'DELETE' });
    toast(`文件夹「${folder.name}」已删除`);
    if (state.currentFolderId === folder.id) {
      state.currentFolderId = null;
      state.currentMessageId = null;
      renderReader(null);
    }
    await loadAccounts();
    await loadMessages();
  } catch (err) { toast(err.message, true); }
}

function filenameFromDisposition(header, fallback) {
  if (!header) return fallback;
  const star = header.match(/filename\*=UTF-8''([^;]+)/i);
  if (star) {
    try { return decodeURIComponent(star[1].trim()); } catch (_) { /* 忽略 */ }
  }
  const plain = header.match(/filename="([^"]+)"/i);
  return plain ? plain[1] : fallback;
}

/// 把当前文件夹「本级」邮件打包成 zip 下载（不含子文件夹）
async function exportFolderZip(folder) {
  closeFolderMenu();
  toast(`正在打包「${folder.name}」…`);
  try {
    const response = await fetch(`/api/folders/${folder.id}/export.zip`);
    if (!response.ok) {
      let message = response.statusText;
      try {
        const data = await response.json();
        if (data && data.error) message = data.error;
      } catch (_) { /* 非 JSON 错误体 */ }
      throw new Error(message);
    }
    const name = filenameFromDisposition(
      response.headers.get('content-disposition'),
      `${folder.name}.zip`,
    );
    const blob = await response.blob();
    await saveBlobTo(blob, null, name);
    toast(`已导出「${name}」（仅当前文件夹本级邮件）`);
  } catch (err) {
    toast(err.message, true);
  }
}

function openFolderDialog(mode, account, target) {
  if (mode === 'create') {
    state.folderAction = {
      mode,
      accountId: account.id,
      parentId: typeof target === 'number' ? target : null,
      folderId: null,
    };
    $('folder-modal-title').textContent = typeof target === 'number' ? '新建子文件夹' : '新建文件夹';
    $('folder-name').value = '';
  } else {
    state.folderAction = {
      mode: 'rename',
      accountId: account.id,
      parentId: null,
      folderId: target.id,
    };
    $('folder-modal-title').textContent = '重命名文件夹';
    $('folder-name').value = target.name;
  }
  openModal('modal-folder');
  $('folder-name').focus();
  $('folder-name').select();
}

// ---------------------------------------------------------------- 邮件列表

async function loadMessages() {
  const wantsSearch = Boolean(state.search);
  if (!state.currentFolderId && !wantsSearch) { renderList(); return; }
  const params = new URLSearchParams({
    page: state.page,
    page_size: state.pageSize,
  });
  if (wantsSearch) {
    params.set('search', state.search);
    let scope = state.scope;
    if (scope === 'folder' && !state.currentFolderId) {
      scope = state.currentAccountId ? 'account' : 'all';
    }
    if (scope === 'account' && !state.currentAccountId) scope = 'all';
    params.set('scope', scope);
    if (scope === 'folder') params.set('folder_id', state.currentFolderId);
    else if (scope === 'account') params.set('account_id', state.currentAccountId);
  } else {
    params.set('folder_id', state.currentFolderId);
  }
  try {
    const page = await api(`/api/messages?${params}`);
    state.total = page.total;
    renderList(page.items);
  } catch (err) { toast(err.message, true); }
}

function folderTypeForMessage(msg) {
  const accountId = (msg && msg.account_id) || state.currentAccountId;
  const folders = state.folders[accountId] || [];
  const folder = folders.find((item) => item.id === msg.folder_id);
  if (folder) return folder.type;
  if (msg.folder_id === state.currentFolderId) {
    const current = (state.folders[state.currentAccountId] || [])
      .find((item) => item.id === state.currentFolderId);
    return current ? current.type : null;
  }
  return null;
}

function renderList(items = []) {
  const list = $('list');
  const footer = $('list-footer');
  list.replaceChildren();
  footer.replaceChildren();

  if (!state.currentFolderId && !state.search) {
    list.append(el('div', { class: 'list-empty' }, '先选择一个文件夹'));
    return;
  }
  if (!items.length) {
    list.append(el('div', { class: 'list-empty' }, state.search ? '没有匹配的邮件' : '这个文件夹还没有邮件，试试「导入 .eml」。'));
  }

  let lastGroup = null;
  let currentBody = list;
  for (const msg of items) {
    if (state.search && state.scope !== 'folder') {
      const key = `${msg.account_id || 0}:${msg.folder_id}`;
      if (key !== lastGroup) {
        lastGroup = key;
        const label = [msg.account_email, msg.folder_name].filter(Boolean).join(' · ') || '未分组';
        const collapsed = state.collapsedGroups.has(key);
        const group = el('div', { class: 'search-group' + (collapsed ? ' collapsed' : '') });
        const header = el('div', {
          class: 'list-group',
          title: collapsed ? '展开分组' : '收起分组',
          onclick: () => {
            const nowCollapsed = group.classList.toggle('collapsed');
            if (nowCollapsed) state.collapsedGroups.add(key);
            else state.collapsedGroups.delete(key);
            header.title = nowCollapsed ? '展开分组' : '收起分组';
          },
        }, [
          el('span', { class: 'group-caret' }, '▾'),
          el('span', { class: 'group-name' }, label),
        ]);
        const body = el('div', { class: 'search-group-body' });
        group.append(header, body);
        list.append(group);
        currentBody = body;
      }
    }
    const folderType = folderTypeForMessage(msg);
    const isDraft = Boolean(msg.is_draft) || folderType === 'drafts';
    const isSent = folderType === 'sent';
    const recipients = (msg.to_addrs || []).join(', ');
    const subtitle = isDraft || isSent
      ? `收件人: ${recipients || '(未填写)'}`
      : (msg.from_name || msg.from_addr || '(未知发件人)');
    const item = el('div', {
      class: 'message-item' + (msg.is_read ? '' : ' unread') + (msg.id === state.currentMessageId ? ' active' : ''),
      'data-id': String(msg.id),
      onclick: () => {
        if (isDraft) openDraftInCompose(msg.id);
        else openMessage(msg.id);
      },
      oncontextmenu: (event) => openMessageMenu(event, msg),
    }, [
      el('div', { class: 'message-top' }, [
        el('div', { class: 'message-subject', title: msg.subject || '(无主题)' },
          (msg.is_starred ? '★ ' : '') + (isDraft ? '【草稿】' : '') + (msg.subject || '(无主题)')),
        el('div', { class: 'message-right' }, [
          el('span', { class: 'message-date' }, fmtDate(msg.date_sent)),
          el('button', {
            class: 'ghost msg-more', title: '更多操作',
            onclick: (event) => { event.stopPropagation(); openMessageMenu(event, msg); },
          }, '⋯'),
        ]),
      ]),
      el('div', { class: 'message-meta' }, [
        el('span', {}, subtitle),
        msg.has_attachments ? el('span', { title: '含附件' }, '📎') : null,
      ]),
      el('div', { class: 'message-snippet' }, fmtSize(msg.size_bytes)),
    ]);
    currentBody.append(item);
  }

  if (state.search) {
    footer.append(el('span', {}, `共 ${state.total} 封 · 已全部显示`));
    return;
  }

  const pages = Math.max(1, Math.ceil(state.total / state.pageSize));
  footer.append(
    el('span', {}, `共 ${state.total} 封 · 第 ${state.page}/${pages} 页`),
    el('div', { style: 'margin-left:auto; display:flex; gap:6px; align-items:center' }, [
      el('button', {
        class: 'ghost', text: '上一页',
        onclick: () => { if (state.page > 1) { state.page -= 1; loadMessages(); } },
      }),
      el('button', {
        class: 'ghost', text: '下一页',
        onclick: () => { if (state.page < pages) { state.page += 1; loadMessages(); } },
      }),
      el('select', {
        onchange: (e) => { state.pageSize = Number(e.target.value); state.page = 1; loadMessages(); },
      }, [25, 50, 100].map((n) => {
        const option = el('option', { value: String(n) }, String(n));
        if (n === state.pageSize) option.selected = true;
        return option;
      })),
    ]),
  );
}

// ---------------------------------------------------------------- 阅读器

async function openMessage(id) {
  try {
    const detail = await api(`/api/messages/${id}`);
    if (detail.is_draft) {
      await openDraftInCompose(id, detail);
      return;
    }
    state.currentMessageId = id;
    renderReader(detail);
    if (isMobileLayout()) setMobileView('reader');
    for (const node of document.querySelectorAll('.message-item')) {
      node.classList.toggle('active', Number(node.dataset.id) === id);
    }

    if (!detail.is_read) {
      await api(`/api/messages/${id}/read`, { method: 'PUT', body: JSON.stringify({ value: true }) });
      detail.is_read = true;
      renderReader(detail);
      const folder = (state.folders[state.currentAccountId] || []).find((f) => f.id === state.currentFolderId);
      if (folder && folder.unread_count > 0) folder.unread_count -= 1;
      renderSidebar();
      loadMessages();
    }
  } catch (err) { toast(err.message, true); }
}

// ---------------------------------------------------------------- 附件预览

// 超过 20MB 不提供预览，只给下载
const PREVIEW_LIMIT = 20 * 1024 * 1024;

function previewKind(contentType) {
  const ct = (contentType || '').toLowerCase();
  if (ct.startsWith('image/') && !ct.includes('svg')) return 'image';
  if (ct === 'application/pdf') return 'pdf';
  if (ct.startsWith('text/') && !ct.includes('html') && !ct.includes('xml')) return 'text';
  if (ct.startsWith('audio/')) return 'audio';
  if (ct.startsWith('video/')) return 'video';
  return null;
}

function canPreview(att) {
  return (att.size_bytes || 0) <= PREVIEW_LIMIT && Boolean(previewKind(att.content_type));
}

function attachmentUrl(detail, att, inline) {
  return `/api/messages/${detail.id}/attachments/${att.id}` + (inline ? '?inline=1' : '');
}

async function openPreview(detail, att) {
  const kind = previewKind(att.content_type);
  if (!kind) return;
  const name = att.filename || `附件 ${att.part_index + 1}`;
  const inlineUrl = attachmentUrl(detail, att, true);

  $('preview-title').textContent = name;
  $('preview-meta').textContent = `${att.content_type || '未知类型'} · ${fmtSize(att.size_bytes)}`;
  const download = $('preview-download');
  download.href = attachmentUrl(detail, att, false);
  download.setAttribute('download', name);

  const body = $('preview-body');
  if (kind === 'image') {
    body.replaceChildren(el('img', { src: inlineUrl, alt: name }));
  } else if (kind === 'pdf') {
    body.replaceChildren(el('iframe', { src: inlineUrl, title: name }));
  } else if (kind === 'audio') {
    body.replaceChildren(el('audio', { src: inlineUrl, controls: '' }));
  } else if (kind === 'video') {
    body.replaceChildren(el('video', { src: inlineUrl, controls: '' }));
  } else {
    body.replaceChildren(el('div', { class: 'preview-hint' }, '加载中…'));
    try {
      const response = await fetch(inlineUrl);
      if (!response.ok) throw new Error(`HTTP ${response.status}`);
      const text = await response.text();
      body.replaceChildren(el('pre', {}, text));
    } catch (err) {
      body.replaceChildren(el('div', { class: 'preview-hint' }, `预览失败：${err.message}`));
    }
  }
  openModal('modal-preview');
}

function cidMap(detail) {
  const map = new Map();
  for (const att of detail.attachments || []) {
    if (att.content_id) map.set(att.content_id, att.id);
  }
  return map;
}

function rewriteCids(html, detail) {
  const map = cidMap(detail);
  if (!map.size) return html;
  return html.replace(/cid:([^"'\s)>]+)/gi, (whole, cid) => {
    const key = decodeURIComponent(cid).replace(/^<|>$/g, '');
    const attId = map.get(key);
    return attId ? `/api/messages/${detail.id}/attachments/${attId}` : whole;
  });
}

// ---------- 回复 / 转发 ----------

function addressOf(name, addr) {
  const cleanName = String(name || '').trim();
  const cleanAddr = String(addr || '').trim();
  if (!cleanAddr) return '';
  return cleanName && cleanName !== cleanAddr ? `${cleanName} <${cleanAddr}>` : cleanAddr;
}

function withSubjectPrefix(subject, prefix) {
  const text = String(subject || '').trim();
  if (!text) return `${prefix}: (无主题)`;
  const pattern = new RegExp(`^${prefix}\\s*[:：]\\s*`, 'i');
  return pattern.test(text) ? text : `${prefix}: ${text}`;
}

/// HTML 正文转纯文本（用 DOMParser 的惰性文档，不加载图片、不执行脚本）。
function messagePlainBody(detail) {
  if (detail.body_text && detail.body_text.trim()) return detail.body_text.trim();
  if (detail.body_html && detail.body_html.trim()) {
    try {
      const doc = new DOMParser().parseFromString(detail.body_html, 'text/html');
      doc.querySelectorAll('script, style, head').forEach((node) => node.remove());
      doc.querySelectorAll('br').forEach((node) => node.replaceWith('\n'));
      doc.querySelectorAll('p, div, tr, li').forEach((node) => node.append('\n'));
      const text = (doc.body ? doc.body.textContent : '') || '';
      return text.replace(/[ \t]+\n/g, '\n').replace(/\n{3,}/g, '\n\n').trim();
    } catch (_) {
      return '';
    }
  }
  return '';
}

function quoteOriginal(detail) {
  const lines = [
    '',
    '------------------ 原始邮件 ------------------',
    `发件人: ${detail.from_name ? detail.from_name + ' ' : ''}<${detail.from_addr || ''}>`,
  ];
  lines.push(`时间: ${detail.date_sent ? fmtFullDate(detail.date_sent) : fmtFullDate(detail.date_received) || '未知'}`);
  lines.push(`收件人: ${(detail.to_addrs || []).join(', ') || '-'}`);
  if (detail.cc_addrs && detail.cc_addrs.length) {
    lines.push(`抄送: ${detail.cc_addrs.join(', ')}`);
  }
  lines.push(`主题: ${detail.subject || '(无主题)'}`);
  lines.push('');
  lines.push(messagePlainBody(detail));
  return lines.join('\n');
}

/// 打开写信页并填入初始内容；`fields.cursor` 决定光标落在哪里。
function openComposeWith(fields = {}) {
  openCompose();
  if (fields.accountId && state.accounts.some((account) => account.id === fields.accountId)) {
    $('cmp-account').value = String(fields.accountId);
  }
  if (fields.to !== undefined) $('cmp-to').value = fields.to;
  if (fields.cc) {
    $('cmp-cc-row').hidden = false;
    $('cmp-cc').value = fields.cc;
  }
  if (fields.subject !== undefined) $('cmp-subject').value = fields.subject;
  if (fields.body) $('cmp-body').value = fields.body;

  if (fields.cursor === 'body') {
    const body = $('cmp-body');
    body.focus();
    body.setSelectionRange(0, 0);
    body.scrollTop = 0;
  } else if (fields.cursor === 'to') {
    $('cmp-to').focus();
  }
  markComposeClean();
}

function replyToMessage(detail) {
  const to = addressOf(detail.from_name, detail.from_addr);
  if (!to) {
    toast('这封邮件没有可回复的发件人地址', true);
    return;
  }
  openComposeWith({
    accountId: state.currentAccountId,
    to: `${to}, `,
    subject: withSubjectPrefix(detail.subject, 'Re'),
    body: `\n\n${quoteOriginal(detail)}`,
    cursor: 'body',
  });
  $('cmp-status').textContent = '';
}

async function forwardMessage(detail) {
  openComposeWith({
    accountId: state.currentAccountId,
    subject: withSubjectPrefix(detail.subject, 'Fwd'),
    body: `\n\n${quoteOriginal(detail)}`,
    cursor: 'to',
  });
  $('cmp-status').textContent = '';

  // 把原邮件的附件一并带上，作为新邮件的附件
  const attachments = detail.attachments || [];
  if (!attachments.length) return;
  $('cmp-status').textContent = `正在读取 ${attachments.length} 个附件…`;
  let added = 0;
  for (const att of attachments) {
    try {
      const res = await fetch(attachmentUrl(detail, att, false));
      if (!res.ok) continue;
      const blob = await res.blob();
      const name = att.filename || `attachment-${att.part_index + 1}`;
      state.composeFiles.push(new File([blob], name, {
        type: att.content_type || blob.type || 'application/octet-stream',
      }));
      added += 1;
    } catch (_) { /* 单个附件失败不影响其它 */ }
  }
  if ($('compose-view').hidden) return; // 用户已关闭写信页
  renderComposeAttachments();
  $('cmp-status').textContent = '';
  if (added) toast(`已带上 ${added} 个原邮件附件`);
}

function renderReader(detail) {
  state.currentDetail = detail || null;
  const reader = $('reader');
  reader.replaceChildren();

  const backBar = el('div', { class: 'mobile-bar reader-mobile-bar' }, [
    el('button', {
      class: 'ghost',
      title: '返回列表',
      onclick: () => setMobileView('list'),
    }, '‹ 列表'),
  ]);

  if (!detail) {
    reader.append(backBar);
    reader.append(el('div', { class: 'reader-empty' }, '选择一封邮件查看内容'));
    return;
  }

  const meta = el('div', { class: 'reader-meta' }, [
    el('div', {}, [el('b', {}, '发件人：'), `${detail.from_name ? detail.from_name + ' ' : ''}<${detail.from_addr || ''}>`]),
    el('div', {}, [el('b', {}, '收件人：'), (detail.to_addrs || []).join(', ') || '-']),
    detail.cc_addrs && detail.cc_addrs.length ? el('div', {}, [el('b', {}, '抄送：'), detail.cc_addrs.join(', ')]) : null,
    detail.bcc_addrs && detail.bcc_addrs.length ? el('div', {}, [el('b', {}, '密送：'), detail.bcc_addrs.join(', ')]) : null,
    el('div', {}, [el('b', {}, '时间：'),
      detail.date_sent
        ? fmtFullDate(detail.date_sent)
        : `未知（接收于 ${fmtFullDate(detail.date_received)}）`]),
    el('div', {}, [el('b', {}, '大小：'), `${fmtSize(detail.size_bytes)} · 来源：${detail.source}`]),
  ]);

  const hasHtmlImages = Boolean(
    detail.body_html && /<img[\s>]/i.test(detail.body_html),
  );
  const toolbar = detail.is_draft
    ? el('div', { class: 'reader-toolbar' }, [
        el('button', { class: 'primary', title: '继续编辑这封草稿', onclick: () => openDraftInCompose(detail.id, detail) }, '编辑草稿'),
        el('button', { class: 'danger', title: '删除这封草稿', onclick: () => deleteMessageById(detail) }, '删除草稿'),
      ])
    : el('div', { class: 'reader-toolbar' }, [
        el('button', { class: 'primary', title: '回复发件人', onclick: () => replyToMessage(detail) }, '回复'),
        el('button', { title: '转发这封邮件', onclick: () => forwardMessage(detail) }, '转发'),
        hasHtmlImages && !state.loadImages
          ? el('span', {
              class: 'reader-hint',
              title: '可在「设置 → 邮件图片」里允许加载外部图片',
            }, '外部图片已拦截（设置里可开启）')
          : null,
      ]);

  const fromLine =
    `${detail.from_name ? detail.from_name + ' ' : ''}<${detail.from_addr || ''}>`;
  const detailsOpen = Boolean(state.showMailDetails);
  const attachmentCount = (detail.attachments || []).length;
  const setDetails = (open) => {
    state.showMailDetails = open;
    localStorage.setItem('mail-details', open ? '1' : '0');
    renderReader(state.currentDetail);
  };
  const head = el('div', { class: 'reader-head' }, [
    el('h1', {}, detail.subject || '(无主题)'),
    el('div', { class: 'reader-headline' }, [
      el('span', { class: 'reader-from', title: fromLine }, fromLine),
      !detailsOpen && attachmentCount
        ? el('button', {
            class: 'ghost reader-attach-badge',
            type: 'button',
            title: '展开详情查看附件',
            onclick: () => setDetails(true),
          }, [
            el('span', { class: 'attach-badge-icon' }, '📎'),
            el('span', { class: 'attach-badge-text' }, `${attachmentCount} 个附件`),
          ])
        : null,
      el('button', {
        class: 'ghost reader-details-toggle',
        type: 'button',
        title: detailsOpen ? '收起详情（含附件列表）' : '显示收件人 / 抄送 / 时间 / 大小 / 附件',
        onclick: () => setDetails(!detailsOpen),
      }, detailsOpen ? '收起详情' : '详情'),
    ]),
    detailsOpen ? meta : null,
  ]);

  const children = [
    backBar,
    head,
    toolbar,
  ];

  // 附件列表放在「详情」里：附件多的时候默认收起，避免把正文挤下去
  if (detailsOpen && detail.attachments && detail.attachments.length) {
    const box = el('div', { class: 'attachments' }, el('h3', {}, `附件（${detail.attachments.length}）`));
    for (const att of detail.attachments) {
      const name = att.filename || `附件 ${att.part_index + 1}`;
      const tooBig = (att.size_bytes || 0) > PREVIEW_LIMIT;
      const previewable = canPreview(att);

      const nameNode = previewable
        ? el('a', {
            href: '#',
            title: '点击预览',
            onclick: (event) => { event.preventDefault(); openPreview(detail, att); },
          }, name)
        : el('span', {}, name);

      const actions = el('div', { class: 'attachment-actions' }, [
        previewable
          ? el('button', { class: 'ghost', text: '预览', onclick: () => openPreview(detail, att) })
          : null,
        el('a', {
          class: 'ghost',
          href: attachmentUrl(detail, att, false),
          download: name,
        }, '下载'),
      ]);

      box.append(el('div', { class: 'attachment-row' }, [
        nameNode,
        el('span', { class: 'attachment-meta' },
          `${att.content_type || '未知类型'} · ${fmtSize(att.size_bytes)}` +
          (tooBig ? ' · 超过 20MB，仅支持下载' : '')),
        actions,
      ]));
    }
    children.push(box);
  }

  if (detail.body_html && detail.body_html.trim()) {
    // 沙箱 iframe：禁用脚本；cid 图片改走附件接口（iframe 是 sandbox 不透明源，
    //  CSP 里必须写明确的 origin，'self' 匹配不到）
    const html = rewriteCids(detail.body_html, detail);
    const origin = location.origin;
    const imgSrc = state.loadImages
      ? `data: ${origin} http: https:`
      : `data: ${origin}`;
    const doc = `<!doctype html><html><head><meta charset="utf-8">
      <meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src ${imgSrc}">
      <style>body{font:15px/1.7 -apple-system,"Segoe UI","PingFang SC",sans-serif;margin:0;padding:14px;color:#1d2330}img{max-width:100%}</style>
      </head><body>${html}</body></html>`;
    // allow-same-origin：正文里的 cid 图片是走 /api 鉴权接口的，Opaque 源不会带 Cookie，
    // 图片会 401/跳登录。脚本仍然被禁用（没有 allow-scripts），安全性不变。
    const frame = el('iframe', { class: 'body-frame', sandbox: 'allow-same-origin', srcdoc: doc });
    frame.addEventListener('load', () => {
      try {
        const height = frame.contentDocument?.documentElement?.scrollHeight;
        if (height) frame.style.height = `${Math.max(420, height + 24)}px`;
      } catch (_) { /* 跨源时忽略 */ }
    });
    children.push(frame);
  } else {
    children.push(el('pre', { class: 'body-text' }, detail.body_text || '(无正文)'));
  }

  reader.append(...children);
  reader.scrollTop = 0;
}

let lastMenuPoint = { x: 0, y: 0 };

function positionContextMenu(menu, x, y) {
  document.body.append(menu);
  const rect = menu.getBoundingClientRect();
  const left = Math.max(6, Math.min(x, window.innerWidth - rect.width - 8));
  const top = Math.max(6, Math.min(y, window.innerHeight - rect.height - 8));
  menu.style.left = `${left}px`;
  menu.style.top = `${top}px`;
}

function appendContextItem(menu, label, action, options = {}) {
  menu.append(el('button', {
    class: options.danger ? 'danger' : '',
    disabled: options.disabled ? '' : null,
    title: options.title || null,
    onclick: (event) => { event.stopPropagation(); closeFolderMenu(); action(); },
  }, label));
}

function isTrashMessage(message) {
  const folders = state.folders[state.currentAccountId] || [];
  const folder = folders.find((item) => item.id === message.folder_id);
  return Boolean(folder && folder.type === 'trash');
}

function openMessageMenu(event, message) {
  event.preventDefault();
  event.stopPropagation();
  lastMenuPoint = { x: event.clientX, y: event.clientY };
  renderMessageMenu(message);
}

function renderMessageMenu(message) {
  closeFolderMenu();
  const menu = el('div', { class: 'context-menu' });
  const isDraft = Boolean(message.is_draft) || folderTypeForMessage(message) === 'drafts';
  if (isDraft) {
    appendContextItem(menu, '编辑草稿', () => openDraftInCompose(message.id));
    appendContextItem(menu, '下载 .eml', () => window.open(`/api/messages/${message.id}/raw`, '_blank'));
    appendContextItem(menu, '删除草稿', () => deleteMessageById(message), { danger: true });
    positionContextMenu(menu, lastMenuPoint.x, lastMenuPoint.y);
    folderMenu = menu;
    return;
  }
  appendContextItem(menu, message.is_starred ? '取消标星' : '标星', () => toggleMessageStar(message));
  appendContextItem(menu, message.is_read ? '标记为未读' : '标记为已读',
    () => setMessageReadState(message, !message.is_read));
  appendContextItem(menu, '移动到…', () => showMoveTargets(message));
  appendContextItem(menu, '下载 .eml', () => window.open(`/api/messages/${message.id}/raw`, '_blank'));
  const inTrash = isTrashMessage(message);
  appendContextItem(
    menu,
    inTrash ? '彻底删除' : '删除（移入废件箱）',
    () => deleteMessageById(message),
    { danger: true },
  );
  positionContextMenu(menu, lastMenuPoint.x, lastMenuPoint.y);
  folderMenu = menu;
}

function showMoveTargets(message) {
  closeFolderMenu();
  // 首页面要求：可移动到任意文件夹，仅排除当前所在文件夹
  const targets = sortedFolders(state.currentAccountId).filter((folder) => folder.id !== message.folder_id);

  const menu = el('div', { class: 'context-menu' });
  appendContextItem(menu, '← 返回', () => renderMessageMenu(message));
  if (!targets.length) {
    appendContextItem(menu, '（没有其他文件夹）', () => {}, { disabled: true });
  }
  for (const folder of targets) {
    appendContextItem(menu, folder.name, () => moveMessageTo(message, folder.id));
  }
  positionContextMenu(menu, lastMenuPoint.x, lastMenuPoint.y);
  folderMenu = menu;
}

async function refreshCurrentMessage() {
  if (!state.currentMessageId) return;
  try {
    renderReader(await api(`/api/messages/${state.currentMessageId}`));
  } catch (_) { /* 邮件可能已被移动或删除 */ }
}

async function toggleMessageStar(message) {
  try {
    await api(`/api/messages/${message.id}/star`, {
      method: 'PUT',
      body: JSON.stringify({ value: !message.is_starred }),
    });
    message.is_starred = !message.is_starred;
    toast(message.is_starred ? '已标星' : '已取消标星');
    await loadMessages();
    refreshCurrentMessage();
  } catch (err) { toast(err.message, true); }
}

async function setMessageReadState(message, value) {
  try {
    await api(`/api/messages/${message.id}/read`, {
      method: 'PUT',
      body: JSON.stringify({ value }),
    });
    message.is_read = value;
    toast(value ? '已标记为已读' : '已标记为未读');
    await loadAccounts();
    await loadMessages();
    refreshCurrentMessage();
  } catch (err) { toast(err.message, true); }
}

async function moveMessageTo(message, folderId) {
  try {
    await api(`/api/messages/${message.id}/move`, {
      method: 'PUT',
      body: JSON.stringify({ folder_id: folderId }),
    });
    toast('邮件已移动');
    if (state.currentMessageId === message.id) {
      state.currentMessageId = null;
      renderReader(null);
    }
    await loadAccounts();
    await loadMessages();
  } catch (err) { toast(err.message, true); }
}

async function deleteMessageById(message) {
  try {
    const isDraft = Boolean(message.is_draft) || folderTypeForMessage(message) === 'drafts';
    if (isDraft && !confirm('删除这封草稿？删除后不可恢复。')) return;
    const result = await api(`/api/messages/${message.id}`, { method: 'DELETE' });
    if (result.discarded_draft) {
      toast('草稿已删除');
      if (state.composeDraftId === message.id) resetComposeState();
    } else if (result.permanent) {
      toast('已彻底删除；下次 POP3 收取会重新下载这封邮件');
    } else {
      toast('已移入废件箱');
    }
    if (state.currentMessageId === message.id) {
      state.currentMessageId = null;
      renderReader(null);
    }
    await loadAccounts();
    await loadMessages();
  } catch (err) { toast(err.message, true); }
}

// ---------------------------------------------------------------- 新建账户 / 文件夹

$('btn-accounts').addEventListener('click', () => {
  renderAccountsModal();
  openModal('modal-accounts');
});

$('account-create').addEventListener('click', () => openAccountForm(null));

function renderAccountsModal() {
  const list = $('account-list');
  list.replaceChildren();
  if (!state.accounts.length) {
    list.append(el('div', { class: 'hint' }, '还没有用户，点「新建用户」创建。'));
    return;
  }
  for (const account of state.accounts) {
    list.append(el('div', { class: 'account-row' }, [
      el('div', { class: 'account-row-main' }, [
        el('div', { class: 'account-row-name' }, account.display_name || account.email_address),
        el('div', {
          class: 'account-row-meta',
          title: account.last_error || '',
        },
          `${account.email_address} · ${account.protocol}` +
          (account.has_password ? ' · 已保存密码' : ' · 未保存密码') +
          (account.last_error ? ' · 连接异常' : '') +
          (account.is_active ? '' : ' · 已停用')),
      ]),
      el('div', { class: 'account-row-actions' }, [
        el('button', { class: 'ghost', text: '测试', onclick: () => testAccount(account) }),
        el('button', { class: 'ghost', text: '编辑', onclick: () => openAccountForm(account) }),
        el('button', { class: 'ghost danger', text: '删除', onclick: () => deleteAccount(account) }),
      ]),
    ]));
  }
}

// 常见邮箱服务商预设：host / port / 是否隐式 SSL
const MAIL_PRESETS = {
  'qq.com': {
    imap: ['imap.qq.com', 993, true],
    pop3: ['pop.qq.com', 995, true],
    smtp: ['smtp.qq.com', 465, true],
  },
  'foxmail.com': {
    imap: ['imap.qq.com', 993, true],
    pop3: ['pop.qq.com', 995, true],
    smtp: ['smtp.qq.com', 465, true],
  },
  'vip.qq.com': {
    imap: ['imap.qq.com', 993, true],
    pop3: ['pop.qq.com', 995, true],
    smtp: ['smtp.qq.com', 465, true],
  },
  '163.com': {
    imap: ['imap.163.com', 993, true],
    pop3: ['pop.163.com', 995, true],
    smtp: ['smtp.163.com', 465, true],
  },
  '126.com': {
    imap: ['imap.126.com', 993, true],
    pop3: ['pop.126.com', 995, true],
    smtp: ['smtp.126.com', 465, true],
  },
  'yeah.net': {
    imap: ['imap.yeah.net', 993, true],
    pop3: ['pop.yeah.net', 995, true],
    smtp: ['smtp.yeah.net', 465, true],
  },
  'sina.com': {
    imap: ['imap.sina.com', 993, true],
    pop3: ['pop3.sina.com', 995, true],
    smtp: ['smtp.sina.com', 465, true],
  },
  'gmail.com': {
    imap: ['imap.gmail.com', 993, true],
    pop3: ['pop.gmail.com', 995, true],
    smtp: ['smtp.gmail.com', 465, true],
  },
  'outlook.com': {
    imap: ['outlook.office365.com', 993, true],
    pop3: ['outlook.office365.com', 995, true],
    smtp: ['smtp-mail.outlook.com', 587, false],
  },
  'hotmail.com': {
    imap: ['outlook.office365.com', 993, true],
    pop3: ['outlook.office365.com', 995, true],
    smtp: ['smtp-mail.outlook.com', 587, false],
  },
  'live.com': {
    imap: ['outlook.office365.com', 993, true],
    pop3: ['outlook.office365.com', 995, true],
    smtp: ['smtp-mail.outlook.com', 587, false],
  },
  'exmail.qq.com': {
    imap: ['imap.exmail.qq.com', 993, true],
    pop3: ['pop.exmail.qq.com', 995, true],
    smtp: ['smtp.exmail.qq.com', 465, true],
  },
};

// 隐式 TLS（SSL）端口；其余（25/110/143/587）按明文/STARTTLS 处理
const IMPLICIT_SSL_PORTS = new Set([465, 993, 995]);

function inferSslFromPort(port) {
  return IMPLICIT_SSL_PORTS.has(Number(port));
}

/// 根据邮箱域名 + 协议自动填充收/发服务器、端口与 SSL
function applyMailPreset() {
  const email = $('acc-email').value.trim().toLowerCase();
  const domain = email.includes('@') ? email.split('@').pop() : '';
  const protocol = $('acc-protocol').value;
  const hint = $('acc-server-hint');
  hint.textContent = '';

  if (protocol === 'local') {
    hint.textContent = '本地虚拟账户不需要服务器，仅用于导入 .eml。';
    return;
  }

  const preset = MAIL_PRESETS[domain];
  if (preset) {
    const incoming = protocol === 'pop3' ? preset.pop3 : preset.imap;
    if (incoming) {
      $('acc-in-host').value = incoming[0];
      $('acc-in-port').value = String(incoming[1]);
      $('acc-in-ssl').checked = incoming[2];
    }
    if (preset.smtp) {
      $('acc-out-host').value = preset.smtp[0];
      $('acc-out-port').value = String(preset.smtp[1]);
      $('acc-out-ssl').checked = preset.smtp[2];
    }
    const needsAuthCode = ['qq.com', 'foxmail.com', 'vip.qq.com', '163.com', '126.com', 'yeah.net'].includes(domain);
    hint.textContent = needsAuthCode
      ? '该邮箱需要在网页版开启 POP3/IMAP/SMTP 服务，并使用「授权码」而不是登录密码。'
      : `已按 ${domain} 自动填充服务器与 SSL 设置。`;
    return;
  }

  // 未知域名：仅在留空时给协议默认值
  if (!$('acc-in-host').value || !$('acc-in-port').value) {
    if (protocol === 'pop3') {
      if (!$('acc-in-port').value) $('acc-in-port').value = '995';
      if (!$('acc-in-ssl').checked) $('acc-in-ssl').checked = true;
    } else {
      if (!$('acc-in-port').value) $('acc-in-port').value = '993';
      if (!$('acc-in-ssl').checked) $('acc-in-ssl').checked = true;
    }
  }
  if (!$('acc-out-port').value) {
    $('acc-out-port').value = '465';
    $('acc-out-ssl').checked = true;
  }
  hint.textContent = '未识别的邮箱域名：已按协议填入常用端口，请核对服务器地址。';
}

let syncPollTimer = null;

function hideSyncProgress() {
  if (syncPollTimer) {
    clearInterval(syncPollTimer);
    syncPollTimer = null;
  }
  $('sync-progress').hidden = true;
}

function setSyncProgress(percent, text, title) {
  const box = $('sync-progress');
  box.hidden = false;
  if (title) $('sync-progress-title').textContent = title;
  $('sync-progress-fill').style.width = `${Math.max(0, Math.min(100, percent))}%`;
  $('sync-progress-text').textContent = text || '';
}

async function syncAccount(account) {
  hideSyncProgress();
  let task;
  try {
    task = await api(`/api/accounts/${account.id}/sync`, { method: 'POST', body: '{}' });
  } catch (err) {
    toast(err.message, true);
    return;
  }

  setSyncProgress(0, '准备中…', `正在收取 ${account.email_address}`);
  syncPollTimer = setInterval(async () => {
    if (!task || !task.id) return;
    try {
      const current = await api(`/api/tasks/${task.id}`);
      const total = current.total || 0;
      const percent = total
        ? Math.min(100, Math.round(((current.processed || 0) / total) * 100))
        : 0;
      $('sync-progress-fill').style.width = `${percent}%`;
      $('sync-progress-text').textContent =
        `已处理 ${current.processed}/${total || '?'} · 新增 ${current.success} · ` +
        `跳过 ${current.skipped} · 失败 ${current.failed}`;

      if (current.status === 'done' || current.status === 'failed') {
        hideSyncProgress();
        if (current.status === 'done') {
          toast(`收取完成：新增 ${current.success} 封，跳过 ${current.skipped}，失败 ${current.failed}`);
        } else {
          const reason = (current.errors && current.errors[0]) || '未知错误';
          toast(`收取失败：${reason}`, true);
        }
        await loadAccounts();
        await loadMessages();
      }
    } catch (err) {
      hideSyncProgress();
      toast(err.message, true);
    }
  }, 700);
}

function accountErrorAdvice(kind, message) {
  if (kind === 'key') return '本机密钥与保存的密码不匹配，请重新填写密码/授权码。';
  if (kind === 'auth') return '认证失败：请检查密码；QQ / 163 / 126 等邮箱要填「授权码」，不是登录密码。';
  if (kind === 'network') return '连接失败：请检查收件/发件服务器地址、端口和 SSL 设置。';
  return message || '连接失败';
}

async function testAccount(account) {
  toast('正在测试连接…');
  try {
    const result = await api(`/api/accounts/${account.id}/test`, { method: 'POST', body: '{}' });
    const incoming = result.incoming || {};
    const outgoing = result.outgoing || {};
    await loadAccounts(); // 刷新红钥匙 / 警告图标

    if (result.ok) {
      toast(`连接正常：${account.email_address}`);
      return;
    }
    const failed = incoming.ok ? outgoing : incoming;
    const advice = result.advice || accountErrorAdvice(failed.kind, failed.message);
    toast(
      `${account.email_address} 连接异常\n${advice}` + (failed.message ? `\n\n${failed.message}` : ''),
      true,
      10000,
    );
  } catch (err) { toast(err.message, true, 10000); }
}

function openAccountForm(account) {
  state.accountEdit = account || null;
  $('acc-modal-title').textContent = account ? '编辑用户' : '新建用户';
  $('acc-email').value = account ? account.email_address : '';
  $('acc-name').value = (account && account.display_name) || '';
  $('acc-protocol').value = (account && account.protocol) || 'local';
  $('acc-username').value = (account && account.username) || '';
  $('acc-in-host').value = (account && account.incoming_host) || '';
  $('acc-in-port').value = account && account.incoming_port != null ? account.incoming_port : '';
  $('acc-out-host').value = (account && account.outgoing_host) || '';
  $('acc-out-port').value = account && account.outgoing_port != null ? account.outgoing_port : '';
  $('acc-in-ssl').checked = account ? account.incoming_ssl !== false : true;
  $('acc-out-ssl').checked = account ? account.outgoing_ssl !== false : true;
  $('acc-server-hint').textContent = '';
  $('acc-password').value = '';
  $('acc-password').placeholder = account ? '留空表示不修改' : '保存在本地加密';
  $('acc-password-hint').textContent = account ? '留空保留原密码，填写新值则覆盖。' : '';
  closeModal('modal-accounts');
  openModal('modal-account');
}

$('acc-submit').addEventListener('click', async () => {
  const editing = state.accountEdit;
  const payload = {
    email_address: $('acc-email').value.trim(),
    display_name: $('acc-name').value.trim() || null,
    protocol: $('acc-protocol').value,
    username: $('acc-username').value.trim() || null,
    incoming_host: $('acc-in-host').value.trim() || null,
    incoming_port: Number($('acc-in-port').value) || null,
    incoming_ssl: $('acc-in-ssl').checked,
    outgoing_host: $('acc-out-host').value.trim() || null,
    outgoing_port: Number($('acc-out-port').value) || null,
    outgoing_ssl: $('acc-out-ssl').checked,
  };
  const password = $('acc-password').value;
  if (password) payload.password = password;
  if (!payload.email_address) { toast('请填写邮箱地址', true); return; }

  try {
    let saved;
    if (editing) {
      saved = await api(`/api/accounts/${editing.id}`, { method: 'PUT', body: JSON.stringify(payload) });
      toast('用户已更新');
    } else {
      saved = await api('/api/accounts', { method: 'POST', body: JSON.stringify(payload) });
      toast('用户已创建');
    }
    closeModal('modal-account');
    state.accountEdit = null;
    await loadAccounts();
    renderAccountsModal();
    openModal('modal-accounts');

    // 保存后自动跑一次连接测试：失败只提示，不回滚保存
    if (saved && saved.protocol !== 'local' && saved.has_password) {
      testAccount(saved);
    }
  } catch (err) { toast(err.message, true); }
});

// 邮箱 / 协议变化时自动匹配服务器与 SSL；手改端口时同步 SSL
$('acc-email').addEventListener('blur', applyMailPreset);
$('acc-protocol').addEventListener('change', applyMailPreset);
$('acc-in-port').addEventListener('change', () => {
  $('acc-in-ssl').checked = inferSslFromPort($('acc-in-port').value);
});
$('acc-out-port').addEventListener('change', () => {
  $('acc-out-ssl').checked = inferSslFromPort($('acc-out-port').value);
});

$('folder-submit').addEventListener('click', async () => {
  const action = state.folderAction;
  const name = $('folder-name').value.trim();
  if (!action) return;
  if (!name) { toast('请填写文件夹名称', true); return; }
  try {
    if (action.mode === 'rename') {
      await api(`/api/folders/${action.folderId}`, {
        method: 'PUT',
        body: JSON.stringify({ name }),
      });
      toast('文件夹已重命名');
    } else {
      await api('/api/folders', {
        method: 'POST',
        body: JSON.stringify({
          account_id: action.accountId,
          name,
          type: 'custom',
          parent_id: action.parentId,
        }),
      });
      toast('文件夹已创建');
    }
    closeModal('modal-folder');
    await loadAccounts();
  } catch (err) { toast(err.message, true); }
});

$('folder-name').addEventListener('keydown', (event) => {
  if (event.key === 'Enter') $('folder-submit').click();
});

// ---------------------------------------------------------------- 写邮件（整页写信，仿 QQ 邮箱）

state.composeFiles = [];
state.composeDraftId = null;
state.composeInitial = '';
state.composeSaving = false;

function composeSnapshot() {
  return JSON.stringify({
    accountId: $('cmp-account').value,
    to: $('cmp-to').value,
    cc: $('cmp-cc-row').hidden ? '' : $('cmp-cc').value,
    bcc: $('cmp-bcc-row').hidden ? '' : $('cmp-bcc').value,
    subject: $('cmp-subject').value,
    body: $('cmp-body').value,
    files: state.composeFiles.map((file) => [file.name, file.size]),
  });
}

function markComposeClean() {
  state.composeInitial = composeSnapshot();
}

function isComposeDirty() {
  return !$('compose-view').hidden && composeSnapshot() !== state.composeInitial;
}

function resetComposeState() {
  state.composeDraftId = null;
  state.composeFiles = [];
  state.composeInitial = '';
  $('cmp-status').textContent = '';
}

function openCompose() {
  if (!state.accounts.length) {
    toast('请先创建用户', true);
    return;
  }
  const select = $('cmp-account');
  select.replaceChildren();
  for (const account of state.accounts) {
    const option = el('option', { value: String(account.id) }, account.display_name || account.email_address);
    if (account.id === state.currentAccountId) option.selected = true;
    select.append(option);
  }
  for (const id of ['cmp-to', 'cmp-cc', 'cmp-bcc', 'cmp-subject', 'cmp-body']) {
    $(id).value = '';
  }
  $('cmp-cc-row').hidden = true;
  $('cmp-bcc-row').hidden = true;
  $('cmp-status').textContent = '';
  state.composeDraftId = null;
  state.composeFiles = [];
  renderComposeAttachments();

  $('main-layout').classList.add('composing');
  $('compose-view').hidden = false;
  $('cmp-to').focus();
  markComposeClean();
}

function closeCompose() {
  $('main-layout').classList.remove('composing');
  $('compose-view').hidden = true;
  if (isMobileLayout()) setMobileView('list');
  resetComposeState();
}

async function requestCloseCompose() {
  if (!isComposeDirty()) {
    closeCompose();
    return;
  }
  if (confirm('保存修改到草稿箱？\n\n确定：保存并关闭\n取消：选择丢弃或继续编辑')) {
    await saveComposeDraft(true);
    return;
  }
  if (confirm('不保存并丢弃本次修改？')) {
    closeCompose();
  }
}

async function openDraftInCompose(id, preloaded = null) {
  if (!state.accounts.length) {
    toast('请先创建用户', true);
    return;
  }
  try {
    const detail = preloaded || await api(`/api/messages/${id}`);
    openCompose();
    const accountId = detail.account_id
      || state.currentAccountId
      || (state.accounts.find((account) => account.email_address === detail.from_addr) || {}).id;
    if (accountId) $('cmp-account').value = String(accountId);
    $('cmp-to').value = (detail.to_addrs || []).join(', ');
    $('cmp-cc').value = (detail.cc_addrs || []).join(', ');
    $('cmp-bcc').value = (detail.bcc_addrs || []).join(', ');
    $('cmp-cc-row').hidden = !(detail.cc_addrs || []).length;
    $('cmp-bcc-row').hidden = !(detail.bcc_addrs || []).length;
    $('cmp-subject').value = detail.subject || '';
    $('cmp-body').value = detail.body_text || messagePlainBody(detail) || '';
    state.composeDraftId = detail.id;

    const attachments = detail.attachments || [];
    if (attachments.length) {
      $('cmp-status').textContent = `正在读取 ${attachments.length} 个草稿附件…`;
    }
    for (const att of attachments) {
      try {
        const res = await fetch(attachmentUrl(detail, att, false));
        if (!res.ok) continue;
        const blob = await res.blob();
        const name = att.filename || `attachment-${att.part_index + 1}`;
        state.composeFiles.push(new File([blob], name, {
          type: att.content_type || blob.type || 'application/octet-stream',
        }));
      } catch (_) { /* 单个附件失败不影响编辑 */ }
    }
    renderComposeAttachments();
    $('cmp-status').textContent = '';
    markComposeClean();
    state.currentMessageId = null;
    for (const node of document.querySelectorAll('.message-item')) node.classList.remove('active');
  } catch (err) {
    $('cmp-status').textContent = '';
    toast(err.message, true);
  }
}

$('btn-compose').addEventListener('click', openCompose);
$('cmp-close').addEventListener('click', requestCloseCompose);

$('cmp-cc-toggle').addEventListener('click', () => {
  const rows = [$('cmp-cc-row'), $('cmp-bcc-row')];
  const show = rows.some((row) => row.hidden);
  for (const row of rows) row.hidden = !show;
});

$('cmp-discard').addEventListener('click', async () => {
  const hasDraft = Boolean(state.composeDraftId);
  const message = hasDraft
    ? '丢弃这封邮件并删除草稿？删除后不可恢复。'
    : '丢弃这封邮件？未保存的内容会丢失。';
  if (!confirm(message)) return;
  const draftId = state.composeDraftId;
  if (draftId) {
    try {
      await api(`/api/messages/${draftId}`, { method: 'DELETE' });
      toast('草稿已删除');
    } catch (err) {
      toast(err.message, true);
      return;
    }
  }
  closeCompose();
  if (draftId) {
    await loadAccounts();
    await loadMessages();
  }
});

// ---------- 附件 ----------

$('cmp-attach').addEventListener('click', () => $('cmp-file-input').click());

$('cmp-file-input').addEventListener('change', (event) => {
  for (const file of event.target.files || []) {
    state.composeFiles.push(file);
  }
  event.target.value = '';
  renderComposeAttachments();
});

function renderComposeAttachments() {
  const box = $('cmp-attachments');
  box.replaceChildren();
  box.hidden = state.composeFiles.length === 0;
  state.composeFiles.forEach((file, index) => {
    box.append(el('div', { class: 'attachment-chip' }, [
      el('span', {}, `${file.name}（${fmtSize(file.size)}）`),
      el('button', {
        type: 'button',
        title: '移除',
        onclick: () => {
          state.composeFiles.splice(index, 1);
          renderComposeAttachments();
        },
      }, '×'),
    ]));
  });
}

async function fileToBase64(file) {
  const bytes = new Uint8Array(await file.arrayBuffer());
  let binary = '';
  const chunkSize = 0x8000;
  for (let offset = 0; offset < bytes.length; offset += chunkSize) {
    binary += String.fromCharCode.apply(null, bytes.subarray(offset, offset + chunkSize));
  }
  return btoa(binary);
}

// ---------- 保存草稿 ----------

async function saveComposeDraft(closeAfter = false) {
  const accountId = Number($('cmp-account').value);
  if (!accountId) {
    toast('请选择发件账户', true);
    return false;
  }
  if (state.composeSaving) return false;
  const attachmentCount = state.composeFiles.length;

  try {
    state.composeSaving = true;
    $('cmp-status').textContent = attachmentCount ? '正在上传附件并保存…' : '正在保存…';
    const attachments = [];
    for (const file of state.composeFiles) {
      attachments.push({
        filename: file.name,
        content_type: file.type || 'application/octet-stream',
        data: await fileToBase64(file),
      });
    }

    const payload = {
      account_id: accountId,
      to: $('cmp-to').value.trim(),
      cc: $('cmp-cc').value.trim(),
      bcc: $('cmp-bcc').value.trim(),
      subject: $('cmp-subject').value.trim(),
      body: $('cmp-body').value,
      attachments,
    };
    if (state.composeDraftId) payload.draft_id = state.composeDraftId;

    const result = await api('/api/messages/draft', {
      method: 'POST',
      body: JSON.stringify(payload),
    });

    state.composeDraftId = result.draft_id || result.id;
    markComposeClean();
    $('cmp-status').textContent = attachmentCount
      ? `草稿已保存（含 ${attachmentCount} 个附件）`
      : '草稿已保存';
    toast(result.created
      ? (attachmentCount ? `草稿已保存（含 ${attachmentCount} 个附件）` : '已保存到草稿箱')
      : '草稿已更新');
    await loadAccounts();
    if (state.currentFolderId) await loadMessages();
    if (closeAfter) closeCompose();
    return true;
  } catch (err) {
    $('cmp-status').textContent = '';
    toast(err.message, true);
    return false;
  } finally {
    state.composeSaving = false;
  }
}

$('cmp-draft').addEventListener('click', async () => {
  await saveComposeDraft(false);
});

// 拖拽文件到写信区域即添加附件
const composeView = $('compose-view');
composeView.addEventListener('dragover', (event) => {
  event.preventDefault();
  composeView.classList.add('dragover');
});
composeView.addEventListener('dragleave', (event) => {
  if (!composeView.contains(event.relatedTarget)) composeView.classList.remove('dragover');
});
composeView.addEventListener('drop', (event) => {
  event.preventDefault();
  composeView.classList.remove('dragover');
  const files = Array.from((event.dataTransfer && event.dataTransfer.files) || []);
  if (!files.length) return;
  state.composeFiles.push(...files);
  renderComposeAttachments();
  toast(`已添加 ${files.length} 个附件`);
});

$('cmp-send').addEventListener('click', async () => {
  const accountId = Number($('cmp-account').value);
  if (!accountId) {
    toast('请选择发件账户', true);
    return;
  }
  if (!$('cmp-to').value.trim()) {
    toast('请填写收件人', true);
    return;
  }
  const attachmentCount = state.composeFiles.length;

  try {
    $('cmp-status').textContent = '正在发送…';
    const attachments = [];
    for (const file of state.composeFiles) {
      attachments.push({
        filename: file.name,
        content_type: file.type || 'application/octet-stream',
        data: await fileToBase64(file),
      });
    }

    const payload = {
      account_id: accountId,
      to: $('cmp-to').value.trim(),
      cc: $('cmp-cc').value.trim(),
      bcc: $('cmp-bcc').value.trim(),
      subject: $('cmp-subject').value.trim(),
      body: $('cmp-body').value,
      attachments,
    };
    if (state.composeDraftId) payload.draft_id = state.composeDraftId;

    const result = await api('/api/messages/send', {
      method: 'POST',
      body: JSON.stringify(payload),
    });

    closeCompose();
    toast(attachmentCount
      ? `已发送（含 ${attachmentCount} 个附件），副本已存入发件箱`
      : '已发送，副本已存入发件箱');
    await loadAccounts();
    selectFolder(accountId, result.folder_id);
  } catch (err) {
    $('cmp-status').textContent = '';
    toast(err.message, true);
  }
});

// ---------------------------------------------------------------- 通讯录

async function loadContacts() {
  try {
    const [contacts, groups] = await Promise.all([
      api('/api/contacts'),
      api('/api/contact-groups'),
    ]);
    state.contacts = contacts;
    state.contactGroups = groups;
  } catch (_) {
    try { state.contacts = await api('/api/contacts'); } catch (_) { state.contacts = []; }
    state.contactGroups = [];
  }
  // 当前分组被删掉时回到「全部」
  if (state.activeGroup !== 'all' && state.activeGroup !== 'none'
    && !state.contactGroups.some((group) => String(group.id) === String(state.activeGroup))) {
    state.activeGroup = 'all';
  }
  renderContacts();
}

function contactMatches(contact, term) {
  if (!term) return true;
  const t = term.toLowerCase();
  return String(contact.name || '').toLowerCase().includes(t)
    || String(contact.email || '').toLowerCase().includes(t);
}

function contactLabel(contact) {
  const name = String(contact.name || '').trim();
  return name || contact.email;
}

function contactAddress(contact) {
  const name = String(contact.name || '').trim();
  return (name && name !== contact.email) ? `${name} <${contact.email}>` : contact.email;
}

function contactInActiveGroup(contact) {
  if (state.activeGroup === 'all') return true;
  if (state.activeGroup === 'none') return !contact.group_id;
  return String(contact.group_id) === String(state.activeGroup);
}

function renderContactGroups() {
  const box = $('contact-groups');
  if (!box) return;
  box.replaceChildren();
  const ungrouped = state.contacts.filter((contact) => !contact.group_id).length;

  const addChip = (key, label, count, options = {}) => {
    const classes = ['group-chip'];
    if (state.activeGroup === key) classes.push('active');
    if (options.extra) classes.push(options.extra);
    box.append(el('span', {
      class: classes.join(' '),
      title: options.title || label,
      onclick: () => { state.activeGroup = key; renderContacts(); },
      oncontextmenu: options.oncontextmenu || null,
    }, [
      label,
      count == null ? null : el('span', { class: 'group-count' }, String(count)),
    ]));
  };

  addChip('all', '全部', state.contacts.length, { title: '全部联系人' });
  addChip('none', '未分组', ungrouped, { title: '没有分组的联系人' });
  for (const group of state.contactGroups) {
    addChip(String(group.id), group.name, group.contact_count, {
      title: `${group.name}（右键可重命名/删除）`,
      oncontextmenu: (event) => openGroupMenu(event, group),
    });
  }
  box.append(el('span', {
    class: 'group-chip add',
    title: '新建分组',
    onclick: () => openGroupDialog(null),
  }, '＋ 分组'));

  // 分页按钮上的联系人总数；为 0 时隐藏
  const badge = $('contacts-count');
  badge.textContent = String(state.contacts.length);
  badge.classList.toggle('zero', state.contacts.length === 0);
}

function renderContacts() {
  const list = $('contacts-list');
  if (!list) return;
  renderContactGroups();

  const search = $('contacts-search');
  const term = (search ? search.value : '').trim();
  const items = state.contacts
    .filter((contact) => contactInActiveGroup(contact) && contactMatches(contact, term));

  list.replaceChildren();
  if (!items.length) {
    const empty = term
      ? '没有匹配的联系人'
      : (state.activeGroup === 'all'
        ? '还没有联系人。收发邮件会自动收集，也可以点「＋」手动添加。'
        : '这个分组里还没有联系人。');
    list.append(el('div', { class: 'contacts-empty' }, empty));
    return;
  }

  for (const contact of items) {
    const label = contactLabel(contact);
    list.append(el('div', {
      class: 'contact-row',
      title: `${label} <${contact.email}>（点击写信，右键更多操作）`,
      onclick: () => composeToContact(contact),
      oncontextmenu: (event) => openContactMenu(event, contact),
    }, [
      el('div', { class: 'contact-avatar' }, (label.trim()[0] || '?').toUpperCase()),
      el('div', { class: 'contact-main' }, [
        el('div', { class: 'contact-name' }, label),
        el('div', { class: 'contact-email' }, contact.email),
      ]),
      contact.group_name
        ? el('span', { class: 'contact-group-tag', title: `分组：${contact.group_name}` }, contact.group_name)
        : null,
    ]));
  }
}

function composeToContact(contact) {
  openCompose();
  $('cmp-to').value = contactAddress(contact) + ', ';
  $('cmp-subject').focus();
}

// ---------- 联系人右键菜单 ----------

let contactMenuPoint = { x: 0, y: 0 };

function openContactMenu(event, contact) {
  event.preventDefault();
  event.stopPropagation();
  contactMenuPoint = { x: event.clientX, y: event.clientY };
  renderContactMenu(contact);
}

function renderContactMenu(contact) {
  closeFolderMenu();
  const menu = el('div', { class: 'context-menu' });
  appendContextItem(menu, '写邮件', () => composeToContact(contact));
  appendContextItem(menu, '编辑', () => openContactDialog(contact));
  appendContextItem(menu, '移动到分组…', () => renderContactGroupTargets(contact));
  appendContextItem(menu, '删除', () => deleteContact(contact), { danger: true });
  positionContextMenu(menu, contactMenuPoint.x, contactMenuPoint.y);
  folderMenu = menu;
}

function renderContactGroupTargets(contact) {
  closeFolderMenu();
  const menu = el('div', { class: 'context-menu' });
  appendContextItem(menu, '← 返回', () => renderContactMenu(contact));

  const ungrouped = !contact.group_id;
  appendContextItem(menu, (ungrouped ? '✓ ' : '') + '未分组',
    () => moveContactToGroup(contact, null), { disabled: ungrouped });

  if (!state.contactGroups.length) {
    appendContextItem(menu, '（还没有分组）', () => {}, { disabled: true });
  }
  for (const group of state.contactGroups) {
    const current = String(contact.group_id) === String(group.id);
    appendContextItem(menu, (current ? '✓ ' : '') + group.name,
      () => moveContactToGroup(contact, group.id), { disabled: current });
  }
  appendContextItem(menu, '新建分组…', () => openGroupDialog(null));

  positionContextMenu(menu, contactMenuPoint.x, contactMenuPoint.y);
  folderMenu = menu;
}

async function moveContactToGroup(contact, groupId) {
  try {
    await api(`/api/contacts/${contact.id}/group`, {
      method: 'PUT',
      body: JSON.stringify({ group_id: groupId }),
    });
    const group = state.contactGroups.find((item) => item.id === groupId);
    toast(group ? `已移动到「${group.name}」` : '已移到「未分组」');
    await loadContacts();
  } catch (err) { toast(err.message, true); }
}

// ---------- 联系人 新建 / 编辑 / 删除 ----------

function fillContactGroupSelect(selectedId) {
  const select = $('contact-group');
  select.replaceChildren();
  select.append(el('option', { value: '' }, '未分组'));
  for (const group of state.contactGroups) {
    select.append(el('option', { value: String(group.id) }, group.name));
  }
  select.value = selectedId == null ? '' : String(selectedId);
}

function openContactDialog(contact = null) {
  state.contactEdit = contact;
  $('contact-modal-title').textContent = contact ? '编辑联系人' : '新建联系人';
  $('contact-name').value = contact ? (contact.name || '') : '';
  $('contact-email').value = contact ? contact.email : '';
  const defaultGroup = contact
    ? contact.group_id
    : (state.activeGroup !== 'all' && state.activeGroup !== 'none' ? Number(state.activeGroup) : null);
  fillContactGroupSelect(defaultGroup);
  openModal('modal-contact');
  setTimeout(() => $('contact-email').focus(), 0);
}

async function submitContact() {
  const email = $('contact-email').value.trim();
  const name = $('contact-name').value.trim();
  const groupValue = $('contact-group').value;
  const groupId = groupValue ? Number(groupValue) : null;
  if (!email) {
    toast('请填写邮箱地址', true);
    $('contact-email').focus();
    return;
  }
  try {
    if (state.contactEdit) {
      await api(`/api/contacts/${state.contactEdit.id}`, {
        method: 'PUT',
        body: JSON.stringify({ email, name }),
      });
      await api(`/api/contacts/${state.contactEdit.id}/group`, {
        method: 'PUT',
        body: JSON.stringify({ group_id: groupId }),
      });
      toast('联系人已更新');
    } else {
      await api('/api/contacts', {
        method: 'POST',
        body: JSON.stringify({ email, name, group_id: groupId }),
      });
      toast('联系人已添加');
    }
    closeModal('modal-contact');
    await loadContacts();
  } catch (err) {
    toast(err.message, true);
  }
}

async function deleteContact(contact) {
  const label = contactLabel(contact);
  if (!confirm(`从通讯录删除「${label}」？不会影响已有邮件。`)) return;
  try {
    await api(`/api/contacts/${contact.id}`, { method: 'DELETE' });
    toast('联系人已删除');
    await loadContacts();
  } catch (err) {
    toast(err.message, true);
  }
}

// ---------- 分组 新建 / 重命名 / 删除 ----------

function openGroupDialog(group = null) {
  state.groupEdit = group;
  $('group-modal-title').textContent = group ? '重命名分组' : '新建分组';
  $('group-name').value = group ? group.name : '';
  openModal('modal-group');
  setTimeout(() => $('group-name').focus(), 0);
}

async function submitGroup() {
  const name = $('group-name').value.trim();
  if (!name) {
    toast('请填写分组名称', true);
    $('group-name').focus();
    return;
  }
  try {
    if (state.groupEdit) {
      await api(`/api/contact-groups/${state.groupEdit.id}`, {
        method: 'PUT',
        body: JSON.stringify({ name }),
      });
      toast('分组已重命名');
    } else {
      const created = await api('/api/contact-groups', {
        method: 'POST',
        body: JSON.stringify({ name }),
      });
      state.activeGroup = String(created.id);
      toast('分组已创建');
    }
    closeModal('modal-group');
    await loadContacts();
  } catch (err) {
    toast(err.message, true);
  }
}

async function deleteGroup(group) {
  if (!confirm(`删除分组「${group.name}」？组内 ${group.contact_count} 个联系人会回到「未分组」，不会被删除。`)) return;
  try {
    await api(`/api/contact-groups/${group.id}`, { method: 'DELETE' });
    if (String(state.activeGroup) === String(group.id)) state.activeGroup = 'all';
    toast('分组已删除');
    await loadContacts();
  } catch (err) { toast(err.message, true); }
}

function openGroupMenu(event, group) {
  event.preventDefault();
  event.stopPropagation();
  closeFolderMenu();
  const menu = el('div', { class: 'context-menu' });
  appendContextItem(menu, '在此分组新建联系人', () => {
    state.activeGroup = String(group.id);
    renderContacts();
    openContactDialog(null);
  });
  appendContextItem(menu, '重命名分组', () => openGroupDialog(group));
  appendContextItem(menu, '删除分组', () => deleteGroup(group), { danger: true });
  positionContextMenu(menu, event.clientX, event.clientY);
  folderMenu = menu;
}

$('contact-add').addEventListener('click', () => openContactDialog(null));
$('contact-submit').addEventListener('click', submitContact);
$('contact-email').addEventListener('keydown', (event) => {
  if (event.key === 'Enter') submitContact();
});
$('contacts-search').addEventListener('input', renderContacts);
$('group-submit').addEventListener('click', submitGroup);
$('group-name').addEventListener('keydown', (event) => {
  if (event.key === 'Enter') submitGroup();
});

// 左侧栏分页：账户 / 通讯录
function switchSidebarTab(tab) {
  const showContacts = tab === 'contacts';
  $('tab-accounts').classList.toggle('active', !showContacts);
  $('tab-contacts').classList.toggle('active', showContacts);
  $('sidebar-content').hidden = showContacts;
  $('contacts-panel').hidden = !showContacts;
  hideSuggest();
  if (showContacts) {
    renderContacts();
    $('contacts-search').focus();
  }
}

$('tab-accounts').addEventListener('click', () => switchSidebarTab('accounts'));
$('tab-contacts').addEventListener('click', () => switchSidebarTab('contacts'));

// 列宽拖拽（左侧栏 / 邮件列表），双击恢复默认
function initColumnResize({ handleId, cssVar, storageKey, min, max, defaultValue }) {
  const layout = $('main-layout');
  const stored = Number(localStorage.getItem(storageKey));
  let width = Number.isFinite(stored) && stored >= min && stored <= max ? stored : defaultValue;

  const apply = (value) => {
    width = value;
    layout.style.setProperty(cssVar, `${Math.round(value)}px`);
  };
  const persist = () => {
    try { localStorage.setItem(storageKey, String(Math.round(width))); } catch (_) { /* 忽略 */ }
  };

  apply(width);

  const handle = $(handleId);
  let startX = 0;
  let startWidth = width;
  let dragging = false;
  let pointerId = null;

  const finish = () => {
    if (!dragging) return;
    dragging = false;
    if (pointerId !== null) {
      try { handle.releasePointerCapture(pointerId); } catch (_) { /* 忽略 */ }
      pointerId = null;
    }
    handle.classList.remove('dragging');
    document.body.classList.remove('resizing');
    persist();
  };

  // Pointer Events：鼠标 / 触屏 / 触控笔通用
  handle.addEventListener('pointerdown', (event) => {
    if (event.pointerType === 'mouse' && event.button !== 0) return;
    event.preventDefault();
    dragging = true;
    startX = event.clientX;
    startWidth = width;
    pointerId = event.pointerId;
    try { handle.setPointerCapture(event.pointerId); } catch (_) { /* 忽略 */ }
    handle.classList.add('dragging');
    document.body.classList.add('resizing');
  });

  handle.addEventListener('pointermove', (event) => {
    if (!dragging) return;
    event.preventDefault();
    apply(Math.min(max, Math.max(min, startWidth + (event.clientX - startX))));
    hideSuggest();
  });

  handle.addEventListener('pointerup', finish);
  handle.addEventListener('pointercancel', finish);
  handle.addEventListener('lostpointercapture', finish);

  handle.addEventListener('dblclick', () => {
    apply(defaultValue);
    persist();
  });
}

initColumnResize({
  handleId: 'sidebar-resizer',
  cssVar: '--sidebar-width',
  storageKey: 'wormail.sidebarWidth',
  min: 180,
  max: 620,
  defaultValue: 240,
});
initColumnResize({
  handleId: 'list-resizer',
  cssVar: '--list-width',
  storageKey: 'wormail.listWidth',
  min: 240,
  max: 760,
  defaultValue: 360,
});

// 写信收件人自动补全（类似搜索引擎的输入推荐）
let suggestBox = null;
let suggestOwner = null;

function hideSuggest() {
  if (suggestBox) {
    suggestBox.hidden = true;
    suggestBox.replaceChildren();
  }
  suggestOwner = null;
}

function ensureSuggestBox() {
  if (!suggestBox) {
    suggestBox = el('div', { class: 'suggest-box', hidden: '' });
    document.body.append(suggestBox);
  }
  return suggestBox;
}

function attachContactAutocomplete(input) {
  const ac = { items: [], active: -1, timer: null };

  const tokenStart = () => {
    const value = input.value;
    return Math.max(
      value.lastIndexOf(','), value.lastIndexOf(';'),
      value.lastIndexOf('，'), value.lastIndexOf('；'),
    ) + 1;
  };

  const draw = () => {
    const box = ensureSuggestBox();
    box.replaceChildren();
    ac.items.forEach((contact, index) => {
      box.append(el('div', {
        class: 'suggest-item' + (index === ac.active ? ' active' : ''),
        onmousedown: (event) => { event.preventDefault(); choose(contact); },
      }, [
        el('span', { class: 'suggest-name' }, contactLabel(contact)),
        el('span', { class: 'suggest-mail' }, contact.email),
      ]));
    });
  };

  const show = (items) => {
    if (!items.length) { hideSuggest(); return; }
    const box = ensureSuggestBox();
    ac.items = items;
    ac.active = 0;
    suggestOwner = input;
    const rect = input.getBoundingClientRect();
    box.style.left = `${Math.round(rect.left)}px`;
    box.style.top = `${Math.round(rect.bottom + 2)}px`;
    box.style.width = `${Math.max(Math.round(rect.width), 240)}px`;
    draw();
    box.hidden = false;
  };

  const choose = (contact) => {
    const start = tokenStart();
    const before = input.value.slice(0, start).replace(/[\s,;，；]+$/, '');
    input.value = (before ? before + ', ' : '') + contactAddress(contact) + ', ';
    hideSuggest();
    input.focus();
  };

  input.addEventListener('input', () => {
    clearTimeout(ac.timer);
    const start = tokenStart();
    const term = input.value.slice(start).trim();
    if (!term) { if (suggestOwner === input) hideSuggest(); return; }
    ac.timer = setTimeout(async () => {
      try {
        const items = await api(`/api/contacts/suggest?q=${encodeURIComponent(term)}&limit=8`);
        if (document.activeElement !== input) return;
        if (input.value.slice(tokenStart()).trim() !== term) return;
        show(items);
      } catch (_) { /* 补全失败不打扰用户 */ }
    }, 120);
  });

  input.addEventListener('keydown', (event) => {
    if (!suggestBox || suggestBox.hidden || suggestOwner !== input) return;
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      ac.active = Math.min(ac.active + 1, ac.items.length - 1);
      draw();
    } else if (event.key === 'ArrowUp') {
      event.preventDefault();
      ac.active = Math.max(ac.active - 1, 0);
      draw();
    } else if (event.key === 'Enter' || event.key === 'Tab') {
      if (ac.active >= 0 && ac.items[ac.active]) {
        event.preventDefault();
        choose(ac.items[ac.active]);
      }
    } else if (event.key === 'Escape') {
      hideSuggest();
    }
  });

  input.addEventListener('blur', () => setTimeout(() => {
    if (suggestOwner === input) hideSuggest();
  }, 150));
}

for (const id of ['cmp-to', 'cmp-cc', 'cmp-bcc']) {
  attachContactAutocomplete($(id));
}

window.addEventListener('resize', hideSuggest);
document.addEventListener('scroll', hideSuggest, true);

// ---------------------------------------------------------------- 导入

$('set-import').addEventListener('click', () => {
  if (!state.accounts.length) { toast('请先创建用户', true); return; }
  fillImportTargets();
  $('imp-progress').hidden = true;
  closeModal('modal-settings');
  openModal('modal-import');
});

function fillImportTargets() {
  const accountSelect = $('imp-account');
  accountSelect.replaceChildren();
  for (const account of state.accounts) {
    const option = el('option', { value: String(account.id) }, account.display_name || account.email_address);
    if (account.id === state.currentAccountId) option.selected = true;
    accountSelect.append(option);
  }
  fillImportFolders();
  accountSelect.onchange = fillImportFolders;

  state.pendingFiles = [];
  $('pick-summary').textContent = '';
  $('file-input').value = '';
  $('dir-input').value = '';
}

function fillImportFolders() {
  const accountId = Number($('imp-account').value);
  const folderSelect = $('imp-folder');
  folderSelect.replaceChildren();
  for (const folder of state.folders[accountId] || []) {
    const option = el('option', { value: String(folder.id) }, folder.name);
    if (folder.id === state.currentFolderId) option.selected = true;
    folderSelect.append(option);
  }
}

$('pick-files').addEventListener('click', () => $('file-input').click());
$('pick-dir').addEventListener('click', () => $('dir-input').click());

function acceptPickedFiles(fileList) {
  const all = Array.from(fileList || []);
  const matched = all.filter((file) => /\.(eml|mail)$/i.test(file.name));
  state.pendingFiles = matched;
  const ignored = all.length - matched.length;
  $('pick-summary').textContent = all.length
    ? `已选择 ${matched.length} 个 .eml 文件${ignored ? `（已忽略 ${ignored} 个非 .eml）` : ''}`
    : '';
}

$('file-input').addEventListener('change', (event) => acceptPickedFiles(event.target.files));
$('dir-input').addEventListener('change', (event) => acceptPickedFiles(event.target.files));

const UPLOAD_BATCH_FILES = 25;
const UPLOAD_BATCH_BYTES = 16 * 1024 * 1024;

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function uploadImportBatch(accountId, folderId, files) {
  const form = new FormData();
  form.append('account_id', String(accountId));
  form.append('folder_id', String(folderId));
  for (const file of files) form.append('files', file, file.name);

  let response;
  try {
    response = await fetch('/api/import/upload', { method: 'POST', body: form });
  } catch (_) {
    throw new Error('上传连接中断');
  }
  if (!response.ok) {
    let message = `上传失败（${response.status}）`;
    try {
      const data = await response.json();
      if (data && data.error) message = data.error;
    } catch (_) { /* 响应体可能不是 JSON */ }
    throw new Error(message);
  }
  return response.json();
}

async function waitImportTask(id, onProgress) {
  for (;;) {
    const task = await api(`/api/tasks/${id}`);
    if (onProgress) onProgress(task);
    if (task.status === 'done' || task.status === 'failed') return task;
    await sleep(300);
  }
}

// 导入一小批；失败时对半拆开重试，最终单个文件仍失败才计入失败。
// progress = { done, success, skipped, failed, errors }
async function importChunk(accountId, folderId, files, baseIndex, total, progress, paints) {
  if (!files.length) return;
  try {
    const task = await uploadImportBatch(accountId, folderId, files);
    const done = await waitImportTask(task.id, (t) => paints.processing(baseIndex, t));
    progress.success += done.success || 0;
    progress.skipped += done.skipped || 0;
    progress.failed += done.failed || 0;
    if (Array.isArray(done.errors)) progress.errors.push(...done.errors);
    progress.done += files.length;
    paints.afterBatch(baseIndex + files.length, total, progress);
  } catch (err) {
    if (files.length === 1) {
      progress.done += 1;
      progress.failed += 1;
      progress.errors.push(`第 ${baseIndex + 1} 个文件失败：${err.message}`);
      paints.afterBatch(baseIndex + 1, total, progress);
      return;
    }
    // 连接中断 / 请求过大：拆成两半重试（相当于自动降级批次大小）
    await sleep(500);
    const mid = Math.ceil(files.length / 2);
    await importChunk(accountId, folderId, files.slice(0, mid), baseIndex, total, progress, paints);
    await importChunk(
      accountId, folderId, files.slice(mid), baseIndex + mid, total, progress, paints,
    );
  }
}

// 大量 .eml 按「文件数 + 总字节」分批：单次请求过大时连接会被服务端提前断开，
// 浏览器只能看到 "Failed to fetch"，所以既要分批，也要在失败时自动拆小重试。
$('imp-submit').addEventListener('click', async () => {
  const accountId = Number($('imp-account').value);
  const folderId = Number($('imp-folder').value);
  if (!accountId || !folderId) { toast('请选择账户和文件夹', true); return; }
  const files = state.pendingFiles || [];
  if (!files.length) { toast('请先选择 .eml 文件或文件夹', true); return; }

  const total = files.length;
  const progress = { done: 0, success: 0, skipped: 0, failed: 0, errors: [] };
  const progressText = $('imp-progress-text');
  const progressFill = $('imp-progress-fill');
  $('imp-progress').hidden = false;
  progressFill.style.width = '0%';

  const paints = {
    processing(index, task) {
      const processed = index + (task.processed || 0);
      progressFill.style.width = `${Math.min(100, Math.round((processed / total) * 100))}%`;
      progressText.textContent =
        `正在导入第 ${Math.min(processed + 1, total)} 个（共 ${total} 个）…`;
    },
    afterBatch(done, _total, p) {
      progressFill.style.width = `${Math.min(100, Math.round((done / total) * 100))}%`;
      progressText.textContent =
        `已处理 ${done}/${total} 个` +
        ` · 成功 ${p.success} · 跳过 ${p.skipped} · 失败 ${p.failed}`;
    },
  };

  let index = 0;
  try {
    while (index < total) {
      const batch = [];
      let bytes = 0;
      while (index < total && batch.length < UPLOAD_BATCH_FILES) {
        const file = files[index];
        if (batch.length > 0 && bytes + file.size > UPLOAD_BATCH_BYTES) break;
        batch.push(file);
        bytes += file.size;
        index += 1;
      }
      progressText.textContent =
        `正在上传第 ${index - batch.length + 1}～${index} 个（共 ${total} 个）…` +
        ` · ${(bytes / 1048576).toFixed(1)} MB`;
      await importChunk(accountId, folderId, batch, index - batch.length, total, progress, paints);
    }

    const summary =
      `导入完成：共 ${total} 个 · 成功 ${progress.success} · 跳过 ${progress.skipped} · 失败 ${progress.failed}`;
    progressText.textContent =
      summary + (progress.errors.length ? `\n最近错误：${progress.errors[progress.errors.length - 1]}` : '');
    toast(summary, progress.failed > 0, 8000);
    state.pendingFiles = [];
    $('pick-summary').textContent = '';
    await loadAccounts();
    await loadMessages();
  } catch (err) {
    progressText.textContent =
      `出错停止：处理到第 ${progress.done} 个 / 共 ${total} 个 —— ${err.message}` +
      `\n（已导入的邮件不会重复；重新选择剩下的文件再导入一次，重复的会自动跳过）`;
    toast(err.message, true, 12000);
  }
});

function renderImportProgress(task) {
  const total = Math.max(task.total || 0, 1);
  const done = task.success + task.skipped + task.failed;
  $('imp-progress-fill').style.width = `${Math.min(100, Math.round((done / total) * 100))}%`;
  const parts = [`状态：${task.status}`];
  if (task.total) parts.push(`共 ${task.total}`);
  parts.push(`成功 ${task.success}`, `跳过 ${task.skipped}`, `失败 ${task.failed}`);
  $('imp-progress-text').textContent = parts.join(' · ') +
    (task.errors?.length ? `\n最近错误：${task.errors[task.errors.length - 1]}` : '');
}

function startTaskPolling() {
  stopTaskPolling();
  state.taskTimer = setInterval(async () => {
    if (!state.importTaskId) return;
    try {
      const task = await api(`/api/tasks/${state.importTaskId}`);
      renderImportProgress(task);
      if (task.status === 'done' || task.status === 'failed') {
        stopTaskPolling();
        toast(
          task.status === 'done'
            ? `导入完成：成功 ${task.success}，跳过 ${task.skipped}，失败 ${task.failed}`
            : '导入失败',
          task.status !== 'done',
        );
        state.pendingFiles = [];
        await loadAccounts();
        await loadMessages();
      }
    } catch (err) {
      stopTaskPolling();
      toast(err.message, true);
    }
  }, 500);
}

function stopTaskPolling() {
  if (state.taskTimer) { clearInterval(state.taskTimer); state.taskTimer = null; }
}

// ---------------------------------------------------------------- 导出

function suggestedBackupName() {
  const now = new Date();
  const pad = (n) => String(n).padStart(2, '0');
  return `wormail-backup-${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(now.getHours())}${pad(now.getMinutes())}.db`;
}

const BACKUP_TYPES = [{
  description: 'SQLite 备份',
  accept: { 'application/octet-stream': ['.db', '.sqlite', '.sqlite3'] },
}];

$('set-export').addEventListener('click', () => {
  closeModal('modal-settings');
  $('exp-progress').hidden = true;
  $('exp-progress-fill').style.width = '0%';
  $('exp-progress-text').textContent = '';
  openModal('modal-export');
});

function setExportProgress(percent, text) {
  $('exp-progress').hidden = false;
  $('exp-progress-fill').style.width = `${Math.max(0, Math.min(100, percent))}%`;
  $('exp-progress-text').textContent = text || '';
}

async function saveBlobTo(blob, handle, fallbackName) {
  if (handle) {
    const writable = await handle.createWritable();
    await writable.write(blob);
    await writable.close();
    return `已导出到 ${handle.name}`;
  }
  const url = URL.createObjectURL(blob);
  const link = el('a', { href: url, download: fallbackName });
  document.body.append(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 10000);
  return '已导出（保存到浏览器下载目录）';
}

// 「选择保存位置并导出」：选位置与导出合在这一个按钮里
$('exp-pick').addEventListener('click', async () => {
  const fileName = suggestedBackupName();

  let handle = null;
  if (typeof window.showSaveFilePicker === 'function') {
    try {
      handle = await window.showSaveFilePicker({ suggestedName: fileName, types: BACKUP_TYPES });
    } catch (err) {
      if (err.name === 'AbortError') return;
      handle = null;
    }
  }

  try {
    $('exp-progress').hidden = false;
    setExportProgress(0, '正在导出…');

    const response = await fetch('/api/export/snapshot', { method: 'POST' });
    if (!response.ok) {
      let message = response.statusText;
      try {
        const data = await response.json();
        if (data && data.error) message = data.error;
      } catch (_) { /* 非 JSON 错误体 */ }
      throw new Error(message);
    }

    const total = Number(response.headers.get('content-length') || 0);
    let blob;
    if (response.body && response.body.getReader) {
      const reader = response.body.getReader();
      const chunks = [];
      let received = 0;
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        chunks.push(value);
        received += value.length;
        const percent = total ? Math.min(99, Math.round((received / total) * 100)) : 0;
        setExportProgress(percent, total
          ? `正在导出… ${percent}%（${fmtSize(received)} / ${fmtSize(total)}）`
          : `正在导出… ${fmtSize(received)}`);
      }
      blob = new Blob(chunks, { type: 'application/octet-stream' });
    } else {
      blob = await response.blob();
    }

    setExportProgress(100, '导出完成，正在写入文件…');
    toast(await saveBlobTo(blob, handle, fileName));
    setExportProgress(100, '导出完成');
    closeModal('modal-export');
  } catch (err) {
    toast(err.message, true);
  }
});

// ---------------------------------------------------------------- 恢复备份

let backupToken = null;
let backupSummary = null;

$('set-backup').addEventListener('click', () => {
  closeModal('modal-settings');
  backupToken = null;
  backupSummary = null;
  $('bak-file').textContent = '未选择';
  $('bak-preview').hidden = true;
  $('bak-input').value = '';
  openModal('modal-backup');
});

$('bak-pick').addEventListener('click', () => $('bak-input').click());

$('bak-input').addEventListener('change', async (event) => {
  const file = event.target.files && event.target.files[0];
  if (!file) return;

  backupToken = null;
  backupSummary = null;
  $('bak-file').textContent = `${file.name}（${fmtSize(file.size)}）`;
  $('bak-preview').hidden = false;
  $('bak-preview').replaceChildren(el('div', { class: 'hint' }, '正在读取备份内容…'));

  const form = new FormData();
  form.append('file', file, file.name);
  try {
    const response = await fetch('/api/import/backup/inspect', { method: 'POST', body: form });
    if (!response.ok) {
      let message = response.statusText;
      try {
        const data = await response.json();
        if (data && data.error) message = data.error;
      } catch (_) { /* 非 JSON 错误体 */ }
      throw new Error(message);
    }
    const summary = await response.json();
    backupToken = summary.token;
    backupSummary = summary;
    renderBackupPreview(summary);
  } catch (err) {
    $('bak-preview').replaceChildren(el('div', { class: 'hint' }, `无法读取备份：${err.message}`));
  }
});

function renderBackupPreview(summary) {
  const box = $('bak-preview');
  const summaryLine = `账户 ${summary.account_count} 个 · 文件夹 ${summary.folder_count} 个 · ` +
    `邮件 ${summary.message_count} 封 · 附件 ${summary.attachment_count} 个 · ` +
    `联系人 ${summary.contact_count || 0} 个 · 文件 ${fmtSize(summary.size_bytes)}`;

  const folders = summary.folders || [];
  const byParent = new Map();
  for (const folder of folders) {
    const key = `${folder.account_id}:${folder.parent_id == null ? 'root' : folder.parent_id}`;
    if (!byParent.has(key)) byParent.set(key, []);
    byParent.get(key).push(folder);
  }

  const tree = el('div', { class: 'backup-tree' });
  for (const account of summary.accounts || []) {
    const group = el('div', { class: 'backup-account' }, [
      el('div', { class: 'backup-account-name' },
        `${account.display_name || account.email_address}（${account.protocol}）`),
    ]);
    const walk = (parentKey, depth) => {
      for (const folder of byParent.get(`${account.id}:${parentKey}`) || []) {
        group.append(el('div', {
          class: 'backup-folder',
          style: `padding-left:${10 + depth * 14}px`,
        }, [
          folderIcon(folder),
          el('span', { class: 'backup-folder-name' }, folder.name),
          el('span', { class: 'backup-folder-count' }, String(folder.message_count)),
        ]));
        walk(folder.id, depth + 1);
      }
    };
    walk('root', 0);
    tree.append(group);
  }

  const warnings = [];
  if (summary.journal_mode === 'wal') {
    warnings.push('这个文件像是直接从 data/wormail.db 复制的数据库（WAL 模式），可能缺少 -wal 文件里的最新数据。建议改用应用内「导出备份」生成的文件。');
  }
  if (summary.has_contacts === false) {
    warnings.push('这是旧版本备份：里面没有通讯录表，恢复后通讯录会为空。');
  }
  if ((summary.account_count || 0) === 0) {
    warnings.push('备份里没有任何账户，恢复会清空当前全部账户。');
  } else if ((summary.account_count || 0) < state.accounts.length) {
    warnings.push(`备份里的账户比当前少（备份 ${summary.account_count} 个，当前 ${state.accounts.length} 个），恢复后多出来的账户会消失。`);
  }
  if ((summary.contact_count || 0) < state.contacts.length) {
    warnings.push(`备份里的联系人比当前少（备份 ${summary.contact_count || 0} 个，当前 ${state.contacts.length} 个），恢复后多出来的联系人会消失。`);
  }

  box.replaceChildren(
    el('h4', {}, '将恢复的内容'),
    el('div', {}, summaryLine),
    el('div', { class: 'hint-block' },
      `当前：${state.accounts.length} 个账户 · ${state.contacts.length} 个联系人`),
    tree,
  );
  for (const text of warnings) {
    box.append(el('div', { class: 'hint-block danger-hint' }, `⚠ ${text}`));
  }
}

/// 恢复 / 撤销之后的统一收尾：刷新界面 + 提示需要重填密码的账户
async function afterRestore(result, prefix) {
  state.currentAccountId = null;
  state.currentFolderId = null;
  state.currentMessageId = null;
  renderSidebar();
  renderReader(null);
  renderList();
  await loadAccounts();
  await loadContacts();

  const required = (result && result.password_required) || [];
  if (required.length) {
    toast(`${prefix}。以下 ${required.length} 个账户需要重新填写密码/授权码：${required.join('、')}`, true);
    renderAccountsModal();
    openModal('modal-accounts');
    const first = state.accounts.find((account) => required.includes(account.email_address));
    if (first) openAccountForm(first);
  } else {
    toast(prefix);
  }
}

$('bak-submit').addEventListener('click', async () => {
  if (!backupToken || !backupSummary) {
    toast('请先选择备份文件', true);
    return;
  }

  const summary = backupSummary;
  const backupAccounts = summary.account_count || 0;
  const backupContacts = summary.contact_count || 0;
  let allowEmpty = false;

  if (backupAccounts === 0) {
    const answer = prompt(
      '备份里没有任何账户，恢复会清空当前全部账户、邮件和通讯录。\n' +
      '如果确认要恢复成空库，请输入「清空」两个字：',
    );
    if (answer !== '清空') return;
    allowEmpty = true;
  }

  const message = [
    '恢复会用备份替换当前全部数据：',
    `当前：${state.accounts.length} 个账户 · ${state.contacts.length} 个联系人`,
    `备份：${backupAccounts} 个账户 · ${backupContacts} 个联系人`,
    '',
    '恢复前会自动保存一份安全副本，可一键撤销。确定继续？',
  ].join('\n');
  if (!confirm(message)) return;

  try {
    const result = await api('/api/import/backup/apply', {
      method: 'POST',
      body: JSON.stringify({ token: backupToken, allow_empty: allowEmpty }),
    });
    closeModal('modal-backup');
    backupToken = null;
    backupSummary = null;
    await afterRestore(result, '已用备份替换当前数据');
  } catch (err) {
    toast(err.message, true);
  }
});

// ---------------------------------------------------------------- 搜索

let searchTimer = null;
$('search').addEventListener('input', (event) => {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(() => {
    state.search = event.target.value.trim();
    state.page = 1;
    loadMessages();
  }, 300);
});

const searchScopeSelect = $('search-scope');
if (searchScopeSelect) {
  searchScopeSelect.value = state.scope;
  searchScopeSelect.addEventListener('change', () => {
    state.scope = searchScopeSelect.value;
    try { localStorage.setItem('wormail.searchScope', state.scope); } catch (_) { /* 忽略 */ }
    state.page = 1;
    if (state.search) loadMessages();
  });
}

// ---------------------------------------------------------------- 设置 / 配色

const THEMES = [
  { id: 'light', label: '默认浅色', colors: ['#f6f7f9', '#ffffff', '#2f6fed'] },
  { id: 'dark', label: '夜间', colors: ['#12161d', '#1a1f27', '#5b8cff'] },
  { id: 'sepia', label: '暖阳', colors: ['#f5eee1', '#fbf6ec', '#b07b3d'] },
  { id: 'mint', label: '薄荷', colors: ['#eaf5ef', '#ffffff', '#2f9e6f'] },
  { id: 'rose', label: '玫瑰', colors: ['#fdf0f3', '#ffffff', '#d6537f'] },
];

function currentTheme() {
  try {
    const saved = localStorage.getItem('wormail.theme');
    return THEMES.some((theme) => theme.id === saved) ? saved : 'light';
  } catch (_) {
    return 'light';
  }
}

function applyTheme(themeId) {
  const id = THEMES.some((theme) => theme.id === themeId) ? themeId : 'light';
  document.documentElement.dataset.theme = id;
  try { localStorage.setItem('wormail.theme', id); } catch (_) { /* 忽略 */ }
}

function renderThemeOptions(selected) {
  const box = $('theme-options');
  box.replaceChildren();
  for (const theme of THEMES) {
    const swatch = el('span', { class: 'theme-swatch' });
    for (const color of theme.colors) {
      const stripe = document.createElement('span');
      stripe.style.background = color;
      swatch.append(stripe);
    }
    box.append(el('button', {
      type: 'button',
      class: 'theme-option' + (theme.id === selected ? ' active' : ''),
      onclick: () => { applyTheme(theme.id); renderThemeOptions(theme.id); },
    }, [swatch, el('span', {}, theme.label)]));
  }
}

async function loadRestorePoint() {
  const box = $('set-restore-point');
  const button = $('set-undo');
  try {
    const point = await api('/api/backups/restore-point');
    if (!point || !point.exists) {
      box.textContent = '暂无安全副本（每次恢复备份前会自动生成一份）。';
      button.disabled = true;
      return;
    }
    const when = fmtFullDate(point.created_at) || '未知时间';
    if ((point.account_count || 0) === 0) {
      box.textContent = `最近的安全副本：${when} · ${fmtSize(point.size_bytes)} · 空库`;
      box.append(el('div', { class: 'hint-block danger-hint' },
        '⚠ 这个安全副本里没有任何账户，撤销会把当前数据清空，已禁用撤销。'));
      button.disabled = true;
      return;
    }
    box.textContent = `最近的安全副本：${when} · ${fmtSize(point.size_bytes)} · ${point.account_count} 个账户`;
    button.disabled = false;
  } catch (err) {
    box.textContent = `读取安全副本失败：${err.message}`;
    button.disabled = true;
  }
}

$('set-undo').addEventListener('click', async () => {
  const info = $('set-restore-point').textContent;
  if (!confirm(`一键撤销会把当前数据换成安全副本的状态：\n${info}\n\n当前数据会变成新的安全副本，可以再切回来。确定继续？`)) {
    return;
  }
  try {
    $('set-undo').disabled = true;
    const result = await api('/api/backups/undo', { method: 'POST' });
    closeModal('modal-settings');
    await afterRestore(result, '已撤销恢复');
  } catch (err) {
    toast(err.message, true);
    await loadRestorePoint();
  }
});

$('btn-settings').addEventListener('click', async () => {
  renderThemeOptions(currentTheme());
  loadRestorePoint();
  loadAuthState(); // 刷新访问密码状态，避免多设备/多标签页时状态过期
  $('set-load-images').checked = state.loadImages;
  try {
    const settings = await api('/api/settings');
    const value = String(settings.pop3_interval_minutes || '0');
    const allowed = ['0', '1', '5', '15', '30', '60'];
    $('set-interval').value = allowed.includes(value) ? value : '0';
    const auto = String(settings.contacts_auto_collect ?? '1').trim().toLowerCase();
    $('set-contacts-auto').checked = !['0', 'false', 'off', 'no'].includes(auto);
  } catch (_) {
    $('set-interval').value = '0';
    $('set-contacts-auto').checked = true;
  }
  openModal('modal-settings');
  loadAuthState().then(loadConfigSection);
  renderNotifySetting();
});

$('set-load-images').addEventListener('change', (event) => {
  setLoadImages(event.target.checked);
  if (state.currentDetail) renderReader(state.currentDetail);
  toast(event.target.checked ? '已允许加载邮件中的外部图片' : '已拦截邮件中的外部图片');
});

$('set-contacts-backfill').addEventListener('click', async () => {
  try {
    const result = await api('/api/contacts/backfill', { method: 'POST' });
    await loadContacts();
    toast(`已从历史邮件补收 ${result.collected ?? 0} 个联系人`);
  } catch (err) { toast(err.message, true); }
});

$('set-save').addEventListener('click', async () => {
  try {
    await api('/api/settings', {
      method: 'PUT',
      body: JSON.stringify({
        pop3_interval_minutes: $('set-interval').value,
        contacts_auto_collect: $('set-contacts-auto').checked ? '1' : '0',
      }),
    });
    toast('设置已保存');
    closeModal('modal-settings');
  } catch (err) { toast(err.message, true); }
});

applyTheme(currentTheme());

// ---------------------------------------------------------------- 新邮件提醒（SSE + 桌面通知）

const NOTIFY_PREF_KEY = 'wormail.notify';

function notifySupported() {
  return typeof window.Notification === 'function' && window.isSecureContext;
}

function notificationsEnabled() {
  try {
    return localStorage.getItem(NOTIFY_PREF_KEY) === '1';
  } catch (_) {
    return false;
  }
}

function setNotifyPref(value) {
  try { localStorage.setItem(NOTIFY_PREF_KEY, value ? '1' : '0'); } catch (_) { /* 忽略 */ }
}

function renderNotifySetting() {
  const box = $('set-notify');
  const hint = $('set-notify-hint');
  if (!box || !hint) return;

  if (!notifySupported()) {
    box.checked = false;
    box.disabled = true;
    hint.textContent = window.isSecureContext
      ? '当前浏览器不支持桌面通知。'
      : '桌面通知需要安全上下文：请用 http://127.0.0.1:8765 打开本机页面（局域网 IP 的 http 页面浏览器不允许通知）。';
    return;
  }

  box.disabled = false;
  box.checked = notificationsEnabled() && Notification.permission === 'granted';
  if (Notification.permission === 'denied') {
    hint.textContent = '通知权限已被浏览器拒绝，请在地址栏左侧的站点设置里重新允许。';
  } else if (!box.checked) {
    hint.textContent = '开启后，页面在后台（最小化/切走）收到新邮件时会弹系统通知；页面在前台时只用页面内提示。';
  } else {
    hint.textContent = '已开启：页面在后台时收到新邮件会弹系统通知。';
  }
}

// 标题显示未读总数：有未读时是「(3) wormail」
function updateTitleUnread() {
  let unread = 0;
  for (const folders of Object.values(state.folders || {})) {
    for (const folder of folders) {
      if (folder.type === 'inbox') unread += folder.unread_count || 0;
    }
  }
  document.title = unread > 0 ? `(${unread}) wormail` : 'wormail';
}

function notifyNewMail(count, accountName) {
  if (!notificationsEnabled()) return;
  if (!notifySupported() || Notification.permission !== 'granted') return;
  if (!document.hidden) return; // 前台只弹页面内提示，避免双重打扰
  try {
    const note = new Notification(`收到 ${count} 封新邮件`, {
      body: accountName,
      tag: 'wormail-new-mail',
      silent: false,
    });
    note.onclick = () => {
      window.focus();
      note.close();
    };
  } catch (_) { /* 某些环境禁止构造 Notification，忽略 */ }
}

let mailEvents = null;

async function handleMailEvent(data) {
  const inserted = Number(data.inserted || 0);
  const account = (state.accounts || []).find((a) => a.id === data.account_id);
  const name = account
    ? (account.display_name || account.email_address)
    : '邮箱';

  if (inserted > 0) {
    toast(`收到 ${inserted} 封新邮件（${name}）`, false, 6000);
    notifyNewMail(inserted, name);
  }

  // 刷新侧栏计数与标题未读
  await loadAccounts();

  // 正在读信/写信时不打断，只更新计数；否则直接刷新当前列表
  const composing = !$('compose-view').hidden;
  const reading = Boolean(state.currentDetail);
  if (!composing && !reading) {
    await loadMessages();
  }
}

function startMailEvents() {
  if (mailEvents || typeof window.EventSource !== 'function') return;
  mailEvents = new EventSource('/api/events');
  mailEvents.addEventListener('mail', (event) => {
    let data;
    try {
      data = JSON.parse(event.data);
    } catch (_) {
      return;
    }
    handleMailEvent(data).catch(() => { /* 刷新失败不影响后续事件 */ });
  });
  // 断线由 EventSource 自动重连；重连成功后会重新收到 hello
  mailEvents.addEventListener('hello', () => {
    if (state.auth && state.auth.enabled && !state.auth.authenticated) return;
  });
}

$('set-notify').addEventListener('change', async (event) => {
  const box = event.target;
  if (!box.checked) {
    setNotifyPref(false);
    renderNotifySetting();
    return;
  }
  if (!notifySupported()) {
    box.checked = false;
    renderNotifySetting();
    return;
  }
  let permission = Notification.permission;
  if (permission === 'default') {
    permission = await Notification.requestPermission().catch(() => 'denied');
  }
  if (permission !== 'granted') {
    box.checked = false;
    setNotifyPref(false);
    toast('浏览器没有授予通知权限，无法开启桌面通知', true);
  } else {
    setNotifyPref(true);
  }
  renderNotifySetting();
});

// ---------------------------------------------------------------- 访问密码

function renderAuthSection() {
  const status = $('set-auth-status');
  if (!status) return;
  const auth = state.auth || {};
  const where = auth.loopback ? '仅本机' : '局域网可访问';
  status.textContent = auth.enabled
    ? `已启用访问密码（绑定 ${auth.bind || '未知'} · ${where}）`
    : `未启用访问密码（绑定 ${auth.bind || '未知'} · ${where}）`;

  const logout = $('set-auth-logout');
  const disable = $('set-auth-disable');
  logout.hidden = !auth.enabled;
  disable.hidden = !auth.enabled;

  const hint = $('set-auth-hint');
  if (!auth.enabled && !auth.loopback) {
    hint.textContent = '⚠ 当前允许局域网访问但没有设置密码：任何能连到该端口的人都能看到全部邮件、删除账户。请立即设置访问密码。';
    hint.className = 'hint-block danger-hint';
  } else if (!auth.enabled) {
    hint.textContent = '仅本机使用可以不设密码；如果要在手机 / 平板上访问，建议设置访问密码。';
    hint.className = 'hint-block';
  } else {
    hint.textContent = '其他设备需要输入密码才能访问；修改密码会让其他设备退出登录。';
    hint.className = 'hint-block';
  }
}

async function loadAuthState() {
  try {
    state.auth = await api('/api/auth/state');
  } catch (_) {
    return;
  }
  renderAuthSection();
  const banner = $('lan-warning');
  if (banner) banner.hidden = Boolean(state.auth.enabled) || Boolean(state.auth.loopback);
  if (!state.auth.enabled && !state.auth.loopback) {
    toast(
      `当前绑定 ${state.auth.bind}，局域网可访问但没有设置访问密码。\n请到「设置 → 访问密码」设置后再用手机访问。`,
      true,
      12000,
    );
  }
}

function configRow(label, value, copyable) {
  const tr = document.createElement('tr');
  const th = document.createElement('th');
  th.textContent = label;
  const td = document.createElement('td');
  const span = document.createElement('span');
  span.textContent = value || '—';
  td.appendChild(span);
  if (copyable && value) {
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'ghost config-copy';
    btn.textContent = '复制';
    btn.addEventListener('click', async () => {
      try {
        await navigator.clipboard.writeText(value);
        btn.textContent = '已复制';
        setTimeout(() => { btn.textContent = '复制'; }, 1200);
      } catch (_) {
        btn.textContent = '复制失败';
      }
    });
    td.appendChild(btn);
  }
  tr.appendChild(th);
  tr.appendChild(td);
  return tr;
}

async function loadConfigSection() {
  const body = $('set-config-table') && $('set-config-table').querySelector('tbody');
  if (!body) return;
  let cfg;
  try {
    cfg = await api('/api/config');
  } catch (_) {
    return;
  }

  body.innerHTML = '';
  body.appendChild(configRow(
    '运行形态',
    cfg.mode === 'portable' ? '便携版（配置与数据都在程序目录）' : '安装版（配置在用户配置目录）',
  ));
  body.appendChild(configRow(
    '数据目录',
    `${cfg.data_dir}\n来源：${cfg.data_dir_source}` +
      (cfg.data_dir_writable === false ? '\n状态：不可写' : ''),
    cfg.data_dir,
  ));
  if (cfg.data_dir_writable === false) {
    body.appendChild(configRow(
      '数据目录不可写',
      `请编辑 ${cfg.config_path}，把 "data_dir" 改成一个可写目录（或删除该字段使用默认目录），保存后重启 wormail。`,
    ));
  }
  body.appendChild(configRow('程序位置', cfg.exe_path, cfg.exe_path));
  body.appendChild(configRow(
    '配置文件',
    (cfg.config_exists ? cfg.config_path : `${cfg.config_path}（不存在，将自动生成）`) +
      (cfg.config_writable === false ? '（不可写）' : ''),
    cfg.config_path,
  ));
  body.appendChild(configRow('日志', cfg.log_path, cfg.log_path));
  body.appendChild(configRow(
    '监听地址',
    cfg.bind + (cfg.loopback ? '（仅本机）' : '（局域网可访问）') + (cfg.bind_from_env ? ' · 来自环境变量' : ''),
  ));
  body.appendChild(configRow('版本', `${cfg.version} · ${cfg.platform}`));

  const note = $('set-config-note');
  if (cfg.portable) {
    note.textContent = '便携模式：config.json 与 data 都在程序目录，整个文件夹可以直接拷走。';
  } else if (cfg.data_dir_writable === false) {
    note.textContent = '当前数据目录不可写。请按上面的提示修改 config.json 的 data_dir 后重启；否则收取/导入/恢复都会失败。';
  } else {
    note.textContent = '安装版：配置固定在用户配置目录；数据目录由 config.json 的 "data_dir" 指定，默认在用户数据目录。';
  }

  // 手机访问：下拉选择网卡地址，再生成二维码
  const hint = $('set-share-hint');
  const select = $('set-ip-select');
  const qrBtn = $('set-qr-open');
  if (!select) return;
  select.innerHTML = '';
  qrBtn.hidden = true;

  if (cfg.loopback) {
    hint.textContent = '当前是「仅本机访问」，手机扫码也打不开。请右键系统托盘图标 →「局域网可访问」，设置好访问密码后再回来。';
    select.hidden = true;
    return;
  }
  if (!cfg.lan_ips || cfg.lan_ips.length === 0) {
    hint.textContent = '没有检测到局域网 IP：请确认电脑已连上 Wi-Fi / 网线。';
    select.hidden = true;
    return;
  }
  select.hidden = false;

  hint.textContent = state.auth && state.auth.enabled
    ? '选择手机要访问的网卡（多网卡时选和手机同一个网段的那个），点「显示二维码」后用手机扫。'
    : '还没有设置访问密码：手机扫码会直接进入，建议先在「访问密码」里设置。多网卡时请选和手机同一网段的那个 IP。';

  const remembered = localStorage.getItem('share-ip');
  let selectedIndex = 0;
  cfg.lan_ips.forEach((item, index) => {
    const option = document.createElement('option');
    option.value = item.ip;
    option.textContent = `${item.ip}${item.name ? `（${item.name}）` : ''}`;
    if (item.ip === remembered) selectedIndex = index;
    select.appendChild(option);
  });
  select.selectedIndex = selectedIndex;

  const currentIp = () => select.value || cfg.lan_ips[0].ip;
  qrBtn.hidden = false;
  qrBtn.onclick = () => {
    const ip = currentIp();
    localStorage.setItem('share-ip', ip);
    window.open(`/qr?ip=${encodeURIComponent(ip)}`, '_blank');
  };
}


function openPasswordDialog() {
  const enabled = Boolean(state.auth && state.auth.enabled);
  $('pw-old-row').hidden = !enabled;
  $('auth-old').value = '';
  $('auth-new').value = '';
  $('auth-confirm').value = '';
  $('password-modal-title').textContent = enabled ? '修改访问密码' : '设置访问密码';
  openModal('modal-password');
  setTimeout(() => $(enabled ? 'auth-old' : 'auth-new').focus(), 0);
}

$('set-auth-password').addEventListener('click', openPasswordDialog);

$('auth-save').addEventListener('click', async () => {
  const enabled = Boolean(state.auth && state.auth.enabled);
  const oldPassword = $('auth-old').value;
  const password = $('auth-new').value;
  const confirm = $('auth-confirm').value;
  if (enabled && !oldPassword) {
    toast('请输入当前密码', true);
    $('auth-old').focus();
    return;
  }
  if (!password) {
    toast('请输入新密码', true);
    $('auth-new').focus();
    return;
  }
  if (password.length < 6) {
    toast('新密码至少 6 位', true);
    $('auth-new').focus();
    return;
  }
  if (password !== confirm) {
    toast('两次输入的密码不一致', true);
    $('auth-confirm').focus();
    return;
  }
  try {
    await api('/api/auth/password', {
      method: 'POST',
      body: JSON.stringify({
        old_password: enabled ? oldPassword : null,
        password,
      }),
    });
    toast('访问密码已保存');
    closeModal('modal-password');
    await loadAuthState();
  } catch (err) {
    toast(err.message, true);
  }
});

$('set-auth-logout').addEventListener('click', async () => {
  try {
    await api('/api/auth/logout', { method: 'POST' });
  } catch (_) { /* 忽略 */ }
  location.replace('/login');
});

$('set-auth-disable').addEventListener('click', async () => {
  const password = prompt('输入当前访问密码以关闭密码保护：');
  if (!password) return;
  try {
    await api('/api/auth/password/disable', {
      method: 'POST',
      body: JSON.stringify({ password }),
    });
    toast('已关闭访问密码');
    await loadAuthState();
  } catch (err) {
    toast(err.message, true);
  }
});

// ---------------------------------------------------------------- 移动端

$('mobile-menu').addEventListener('click', () => setMobileView('accounts'));
$('mobile-back-accounts').addEventListener('click', () => setMobileView('accounts'));
$('mobile-compose').addEventListener('click', openCompose);

window.addEventListener('resize', () => {
  const layout = $('main-layout');
  if (!isMobileLayout()) {
    delete layout.dataset.mobileView;
    return;
  }
  if (!layout.dataset.mobileView) {
    setMobileView(state.currentFolderId ? 'list' : 'accounts');
  }
});

// ---------------------------------------------------------------- 启动

$('lan-warning-set').addEventListener('click', () => openPasswordDialog());
startMailEvents();

// 长时间在后台时 SSE 可能被系统挂起，切回页面补一次数据
let hiddenSince = 0;
document.addEventListener('visibilitychange', () => {
  if (document.hidden) {
    hiddenSince = Date.now();
    return;
  }
  const away = hiddenSince ? Date.now() - hiddenSince : 0;
  hiddenSince = 0;
  if (away > 30 * 1000) {
    loadAccounts().then(() => {
      if (!state.currentDetail && $('compose-view').hidden) loadMessages();
    }).catch(() => {});
  }
});


loadAuthState();

loadAccounts().then(() => {
  if (isMobileLayout()) {
    setMobileView(state.currentFolderId ? 'list' : 'accounts');
  }
}).catch((err) => {
  toast(`加载失败：${err.message}`, true);
  $('sidebar-content').replaceChildren(el('div', { class: 'sidebar-empty' }, `加载失败：${err.message}`));
});
loadContacts();
