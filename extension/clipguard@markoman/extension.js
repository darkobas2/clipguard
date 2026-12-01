/*
 * ClipGuard — Metadata-only clipboard indicator & D-Bus bridge for GNOME Shell (51+).
 *
 * Security guarantee:
 *   This extension NEVER calls transfer_async, read_async, get_text, or
 *   get_content on any selection. It inspects ONLY selection-owner change
 *   events and offered MIME type names (get_mimetypes()).
 */

import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import GObject from 'gi://GObject';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';
import St from 'gi://St';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';

const DBUS_IFACE_XML = `
<node>
  <interface name="io.github.darkobas2.ClipGuard">
    <method name="GetStatus">
      <arg type="s" direction="out" name="json"/>
    </method>
    <method name="Clear">
      <arg type="s" direction="in" name="target"/>
      <arg type="b" direction="out" name="ok"/>
    </method>
    <signal name="Changed">
      <arg type="s" name="json"/>
    </signal>
  </interface>
</node>
`;

const DBUS_OBJECT_PATH = '/io/github/darkobas2/ClipGuard';

const SECRET_MIME_PATTERNS = [
    'x-kde-passwordmanagerhint',
    'application/x-password',
    'application/x-keepass',
    'application/x-bitwarden',
    'x-secret',
    'password',
];

/**
 * Classify offered MIME types without ever reading selection bytes.
 * @param {string[]} mimeTypes
 * @returns {{kind: string, isSecret: boolean, isEmpty: boolean}}
 */
function classifyMimeTypes(mimeTypes) {
    if (!mimeTypes || mimeTypes.length === 0)
        return {kind: 'Empty', isSecret: false, isEmpty: true};

    const lower = mimeTypes.map(m => m.toLowerCase());
    const isSecret = lower.some(m =>
        SECRET_MIME_PATTERNS.some(pat => m.includes(pat))
    );
    if (isSecret)
        return {kind: 'Secret (protected)', isSecret: true, isEmpty: false};

    if (lower.some(m => m === 'text/uri-list' || m === 'x-special/gnome-copied-files'))
        return {kind: 'Files / URIs', isSecret: false, isEmpty: false};

    const imageMime = lower.find(m => m.startsWith('image/'));
    if (imageMime) {
        const subtype = imageMime.split('/')[1]?.split(';')[0]?.toUpperCase() || 'IMG';
        return {kind: `Image (${subtype})`, isSecret: false, isEmpty: false};
    }

    if (lower.some(m => m.startsWith('text/html') || m.startsWith('text/rtf')))
        return {kind: 'Rich Text', isSecret: false, isEmpty: false};

    if (lower.some(m => m.startsWith('text/') || m === 'utf8_string' || m === 'string'))
        return {kind: 'Plain Text', isSecret: false, isEmpty: false};

    return {kind: `Data (${mimeTypes[0]})`, isSecret: false, isEmpty: false};
}

/**
 * Elapsed seconds since monotonic timestamp in microseconds, or null.
 * @param {number|null} updatedAtUs
 * @returns {number|null}
 */
function ageSeconds(updatedAtUs) {
    if (updatedAtUs === null)
        return null;
    return Math.max(0, Math.floor((GLib.get_monotonic_time() - updatedAtUs) / 1_000_000));
}

/**
 * Format elapsed time for UI display.
 * @param {number|null} updatedAtUs
 * @returns {string}
 */
function formatAge(updatedAtUs) {
    const secs = ageSeconds(updatedAtUs);
    if (secs === null)
        return '—';
    if (secs < 5)
        return 'just now';
    if (secs < 60)
        return `${secs}s ago`;
    const mins = Math.floor(secs / 60);
    if (mins < 60)
        return `${mins}m ago`;
    const hrs = Math.floor(mins / 60);
    return `${hrs}h ago`;
}

/**
 * Return the human-readable name of the currently focused app, if any.
 * @returns {string}
 */
function getFocusedAppName() {
    try {
        const focusWin = global.display.get_focus_window();
        if (!focusWin)
            return 'Unknown';
        const tracker = Shell.WindowTracker.get_default();
        const app = tracker.get_window_app(focusWin);
        if (app)
            return app.get_name();
        return focusWin.get_wm_class() || 'Unknown';
    } catch {
        return 'Unknown';
    }
}

function makeEmptyBufferState() {
    return {
        isEmpty: true,
        isSecret: false,
        kind: 'Empty',
        mimeTypes: [],
        sourceApp: null,
        updatedAtUs: null,
        owner: null,
    };
}

const ClipGuardIndicator = GObject.registerClass(
class ClipGuardIndicator extends PanelMenu.Button {
    _init() {
        super._init(0.0, 'ClipGuard');

        this._selection = global.display.get_selection();
        this._mostRecent = null; // 'clipboard' | 'primary' | null
        this._state = {
            clipboard: makeEmptyBufferState(),
            primary: makeEmptyBufferState(),
        };

        // Top-bar compact widget: [C pill] [P pill]
        this._box = new St.BoxLayout({
            style_class: 'clipguard-panel-box',
            y_align: Clutter.ActorAlign.CENTER,
        });

        this._clipBadge = new St.Label({
            text: 'C',
            style_class: 'clipguard-badge clipguard-empty',
            y_align: Clutter.ActorAlign.CENTER,
        });

        this._primBadge = new St.Label({
            text: 'P',
            style_class: 'clipguard-badge clipguard-empty',
            y_align: Clutter.ActorAlign.CENTER,
        });

        this._box.add_child(this._clipBadge);
        this._box.add_child(this._primBadge);
        this.add_child(this._box);

        this._buildMenu();
        this._readInitialMetadata();
        this._exportDbus();

        this._ownerChangedId = this._selection.connect(
            'owner-changed',
            (_selection, selectionType, selectionSource) => {
                this._onOwnerChanged(selectionType, selectionSource);
            }
        );

        this._menuOpenId = this.menu.connect('open-state-changed', (_menu, isOpen) => {
            if (isOpen)
                this._updateMenu();
        });
    }

    _exportDbus() {
        this._dbus = Gio.DBusExportedObject.wrapJSObject(DBUS_IFACE_XML, this);
        this._dbus.export(Gio.DBus.session, DBUS_OBJECT_PATH);
    }

    /** D-Bus method: returns JSON metadata snapshot (never clipboard bytes). */
    GetStatus() {
        return JSON.stringify(this._snapshot());
    }

    /** D-Bus method: clears 'clipboard', 'primary', or 'both'. */
    Clear(target) {
        if (target === 'clipboard') {
            this._clearSelection(Meta.SelectionType.SELECTION_CLIPBOARD);
            return true;
        }
        if (target === 'primary') {
            this._clearSelection(Meta.SelectionType.SELECTION_PRIMARY);
            return true;
        }
        if (target === 'both') {
            this._clearSelection(Meta.SelectionType.SELECTION_CLIPBOARD);
            this._clearSelection(Meta.SelectionType.SELECTION_PRIMARY);
            return true;
        }
        return false;
    }

    _snapshot() {
        const serialize = buf => ({
            empty: buf.isEmpty,
            secret: buf.isSecret,
            kind: buf.kind,
            mime_count: buf.mimeTypes.length,
            source_app: buf.sourceApp,
            age_secs: ageSeconds(buf.updatedAtUs),
        });

        return {
            most_recent: this._mostRecent,
            clipboard: serialize(this._state.clipboard),
            primary: serialize(this._state.primary),
        };
    }

    _emitChanged() {
        if (!this._dbus)
            return;
        try {
            this._dbus.emit_signal(
                'Changed',
                new GLib.Variant('(s)', [JSON.stringify(this._snapshot())])
            );
        } catch {
            // Ignore D-Bus emit failures during teardown
        }
    }

    _buildMenu() {
        this._clipHeader = new PopupMenu.PopupMenuItem('CLIPBOARD  (Ctrl+V / Ctrl+Shift+V)', {
            reactive: false,
            style_class: 'clipguard-section-header',
        });
        this.menu.addMenuItem(this._clipHeader);

        this._clipDetails = new PopupMenu.PopupMenuItem('Empty', {
            reactive: false,
            style_class: 'clipguard-details',
        });
        this.menu.addMenuItem(this._clipDetails);

        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());

        this._primHeader = new PopupMenu.PopupMenuItem('PRIMARY  (Middle-click / Shift+Insert)', {
            reactive: false,
            style_class: 'clipguard-section-header',
        });
        this.menu.addMenuItem(this._primHeader);

        this._primDetails = new PopupMenu.PopupMenuItem('Empty', {
            reactive: false,
            style_class: 'clipguard-details',
        });
        this.menu.addMenuItem(this._primDetails);

        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());

        const clearClipItem = new PopupMenu.PopupMenuItem('Clear CLIPBOARD');
        clearClipItem.connect('activate', () => this._clearSelection(Meta.SelectionType.SELECTION_CLIPBOARD));
        this.menu.addMenuItem(clearClipItem);

        const clearPrimItem = new PopupMenu.PopupMenuItem('Clear PRIMARY');
        clearPrimItem.connect('activate', () => this._clearSelection(Meta.SelectionType.SELECTION_PRIMARY));
        this.menu.addMenuItem(clearPrimItem);

        const clearBothItem = new PopupMenu.PopupMenuItem('Clear Both Buffers');
        clearBothItem.connect('activate', () => {
            this._clearSelection(Meta.SelectionType.SELECTION_CLIPBOARD);
            this._clearSelection(Meta.SelectionType.SELECTION_PRIMARY);
        });
        this.menu.addMenuItem(clearBothItem);

        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());

        const privacyNote = new PopupMenu.PopupMenuItem('Metadata only — clipboard contents are never read', {
            reactive: false,
            style_class: 'clipguard-privacy-note',
        });
        this.menu.addMenuItem(privacyNote);
    }

    _readInitialMetadata() {
        this._refreshBufferMetadata('clipboard', Meta.SelectionType.SELECTION_CLIPBOARD, null, false);
        this._refreshBufferMetadata('primary', Meta.SelectionType.SELECTION_PRIMARY, null, false);
        this._updatePanel();
        this._updateMenu();
    }

    _refreshBufferMetadata(key, selectionType, selectionSource, isEvent) {
        let mimeTypes = [];
        try {
            if (selectionSource)
                mimeTypes = selectionSource.get_mimetypes() || [];
            else
                mimeTypes = this._selection.get_mimetypes(selectionType) || [];
        } catch {
            mimeTypes = [];
        }

        const info = classifyMimeTypes(mimeTypes);
        const buf = this._state[key];
        buf.isEmpty = info.isEmpty;
        buf.isSecret = info.isSecret;
        buf.kind = info.kind;
        buf.mimeTypes = mimeTypes;
        buf.owner = info.isEmpty ? null : selectionSource;

        if (info.isEmpty) {
            buf.sourceApp = null;
            buf.updatedAtUs = null;
            if (this._mostRecent === key) {
                const other = key === 'clipboard' ? 'primary' : 'clipboard';
                this._mostRecent = this._state[other].isEmpty ? null : other;
            }
        } else if (isEvent) {
            buf.sourceApp = getFocusedAppName();
            buf.updatedAtUs = GLib.get_monotonic_time();
            this._mostRecent = key;
        }
    }

    _onOwnerChanged(selectionType, selectionSource) {
        if (selectionType === Meta.SelectionType.SELECTION_CLIPBOARD)
            this._refreshBufferMetadata('clipboard', selectionType, selectionSource, true);
        else if (selectionType === Meta.SelectionType.SELECTION_PRIMARY)
            this._refreshBufferMetadata('primary', selectionType, selectionSource, true);
        else
            return;

        this._updatePanel();
        if (this.menu.isOpen)
            this._updateMenu();
        this._emitChanged();
    }

    _clearSelection(selectionType) {
        const key = selectionType === Meta.SelectionType.SELECTION_CLIPBOARD ? 'clipboard' : 'primary';
        const buf = this._state[key];

        try {
            if (buf.owner) {
                this._selection.unset_owner(selectionType, buf.owner);
            } else {
                const stType = selectionType === Meta.SelectionType.SELECTION_CLIPBOARD
                    ? St.ClipboardType.CLIPBOARD
                    : St.ClipboardType.PRIMARY;
                St.Clipboard.get_default().set_text(stType, '');
            }
        } catch {
            const stType = selectionType === Meta.SelectionType.SELECTION_CLIPBOARD
                ? St.ClipboardType.CLIPBOARD
                : St.ClipboardType.PRIMARY;
            St.Clipboard.get_default().set_text(stType, '');
        }
    }

    _styleBadge(label, letter, buf, isRecent) {
        let text = letter;
        let cls = 'clipguard-badge';

        if (buf.isEmpty) {
            cls += ' clipguard-empty';
        } else if (buf.isSecret) {
            text = `${letter}🔒`;
            cls += isRecent ? ' clipguard-secret-recent' : ' clipguard-secret';
        } else if (isRecent) {
            text = `●${letter}`;
            cls += ' clipguard-recent';
        } else {
            cls += ' clipguard-active';
        }

        label.text = text;
        label.style_class = cls;
    }

    _updatePanel() {
        this._styleBadge(
            this._clipBadge,
            'C',
            this._state.clipboard,
            this._mostRecent === 'clipboard'
        );
        this._styleBadge(
            this._primBadge,
            'P',
            this._state.primary,
            this._mostRecent === 'primary'
        );
    }

    _formatDetails(buf, isRecent) {
        if (buf.isEmpty)
            return 'Empty';
        const parts = [buf.kind];
        if (buf.sourceApp)
            parts.push(`from ${buf.sourceApp}`);
        if (buf.updatedAtUs !== null)
            parts.push(formatAge(buf.updatedAtUs));
        if (isRecent)
            parts.unshift('★ Latest');
        return parts.join('  •  ');
    }

    _updateMenu() {
        this._clipDetails.label.text = this._formatDetails(
            this._state.clipboard,
            this._mostRecent === 'clipboard'
        );
        this._primDetails.label.text = this._formatDetails(
            this._state.primary,
            this._mostRecent === 'primary'
        );
    }

    destroy() {
        if (this._dbus) {
            this._dbus.unexport();
            this._dbus = null;
        }
        if (this._ownerChangedId) {
            this._selection.disconnect(this._ownerChangedId);
            this._ownerChangedId = 0;
        }
        if (this._menuOpenId) {
            this.menu.disconnect(this._menuOpenId);
            this._menuOpenId = 0;
        }
        super.destroy();
    }
});

export default class ClipGuardExtension extends Extension {
    enable() {
        this._indicator = new ClipGuardIndicator();
        Main.panel.addToStatusArea(this.uuid, this._indicator);
    }

    disable() {
        if (this._indicator) {
            this._indicator.destroy();
            this._indicator = null;
        }
    }
}
