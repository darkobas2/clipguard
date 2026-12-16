/*
 * ClipGuard — Clipboard indicator, optional C → P text mirror & D-Bus bridge for GNOME Shell (51+).
 *
 * Security & UX guarantee:
 *   - By default (mirror disabled), ClipGuard is strictly zero-read: it NEVER
 *     calls transfer_async, read_async, get_text, or get_content on any
 *     selection, inspecting ONLY owner-changed events and offered MIME names.
 *   - When optional C → P text mirroring is enabled by the user, ClipGuard
 *     mirrors strictly one-way (CLIPBOARD → PRIMARY) so explicit copies and
 *     TUI OSC 52 copies populate PRIMARY for middle-click without PRIMARY
 *     selections (browser URL bars, drag-selects, highlight-to-replace) ever
 *     clobbering CLIPBOARD. It checks offered MIME types FIRST, skips secrets,
 *     files/URIs, images, and binary payloads, and skips redundant writes when
 *     PRIMARY already holds the same text.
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
    <method name="SetMirror">
      <arg type="b" direction="in" name="enabled"/>
      <arg type="b" direction="out" name="mirror_enabled"/>
    </method>
    <signal name="Changed">
      <arg type="s" name="json"/>
    </signal>
  </interface>
</node>
`;

const DBUS_OBJECT_PATH = '/io/github/darkobas2/ClipGuard';

const MIRROR_DEBOUNCE_MS = 30;
const DUAL_COPY_COALESCE_US = 45_000;
const MIRROR_SUPPRESS_US = 250_000;
const MAX_MIRROR_CHARS = 1_048_576;

const SECRET_MIME_PATTERNS = [
    'x-kde-passwordmanagerhint',
    'application/x-password',
    'application/x-keepass',
    'application/x-bitwarden',
    'x-secret',
    'password',
];

function configFilePath() {
    return GLib.build_filenamev([GLib.get_user_config_dir(), 'clipguard', 'config.json']);
}

function loadMirrorPreference() {
    try {
        const path = configFilePath();
        if (!GLib.file_test(path, GLib.FileTest.EXISTS))
            return false;
        const [ok, bytes] = GLib.file_get_contents(path);
        if (!ok || !bytes)
            return false;
        const text = new TextDecoder('utf-8').decode(bytes);
        const parsed = JSON.parse(text);
        return Boolean(parsed?.mirror);
    } catch {
        return false;
    }
}

function saveMirrorPreference(enabled) {
    try {
        const path = configFilePath();
        const dir = GLib.path_get_dirname(path);
        GLib.mkdir_with_parents(dir, 0o700);
        const payload = `${JSON.stringify({mirror: Boolean(enabled)}, null, 2)}\n`;
        GLib.file_set_contents(path, payload);
    } catch {
        // Best-effort persistence
    }
}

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
 * Return true only if the buffer is safe, non-secret text eligible for C → P mirroring.
 * Excludes secrets, copied files/URIs, images, and non-text binary buffers.
 * @param {{kind: string, isSecret: boolean, isEmpty: boolean}} info
 * @param {string[]} mimeTypes
 * @returns {boolean}
 */
function isMirrorableText(info, mimeTypes) {
    if (!info || info.isEmpty || info.isSecret)
        return false;
    if (info.kind !== 'Plain Text' && info.kind !== 'Rich Text')
        return false;
    const lower = (mimeTypes || []).map(m => m.toLowerCase());
    return lower.some(m =>
        m.startsWith('text/plain') || m === 'utf8_string' || m === 'string' || m === 'text'
    );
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
        isMirrored: false,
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

        this._destroyed = false;
        this._selection = global.display.get_selection();
        this._mirrorEnabled = loadMirrorPreference();
        this._mirrorTimerId = 0;
        this._mirrorSeq = 0;
        this._expectingMirroredPrimary = false;
        this._suppressPrimaryMirrorEventUntilUs = 0;
        this._pendingMirrorSourceApp = null;
        this._mostRecent = null; // 'clipboard' | 'primary' | null
        this._state = {
            clipboard: makeEmptyBufferState(),
            primary: makeEmptyBufferState(),
        };

        // Top-bar compact widget: [C pill] [→] [P pill]
        this._box = new St.BoxLayout({
            style_class: 'clipguard-panel-box',
            y_align: Clutter.ActorAlign.CENTER,
        });

        this._clipBadge = new St.Label({
            text: 'C',
            style_class: 'clipguard-badge clipguard-empty',
            y_align: Clutter.ActorAlign.CENTER,
        });

        this._mirrorIcon = new St.Label({
            text: '→',
            style_class: 'clipguard-mirror-icon',
            y_align: Clutter.ActorAlign.CENTER,
            visible: this._mirrorEnabled,
        });

        this._primBadge = new St.Label({
            text: 'P',
            style_class: 'clipguard-badge clipguard-empty',
            y_align: Clutter.ActorAlign.CENTER,
        });

        this._box.add_child(this._clipBadge);
        this._box.add_child(this._mirrorIcon);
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
        this._cancelMirrorTimer();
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

    /** D-Bus method: enables or disables optional C → P plain-text mirroring. */
    SetMirror(enabled) {
        return this._setMirrorEnabled(Boolean(enabled), true);
    }

    _setMirrorEnabled(enabled, persist) {
        if (this._mirrorEnabled === enabled)
            return this._mirrorEnabled;

        this._mirrorEnabled = enabled;
        this._mirrorSeq++;
        this._cancelMirrorTimer();

        if (persist)
            saveMirrorPreference(enabled);

        if (this._mirrorSwitch && this._mirrorSwitch.state !== enabled)
            this._mirrorSwitch.setToggleState(enabled);

        this._updatePanel();
        this._updatePrivacyNote();

        if (enabled) {
            const clipBuf = this._state.clipboard;
            const primBuf = this._state.primary;
            if (isMirrorableText(clipBuf, clipBuf.mimeTypes) && !primBuf.isSecret)
                this._scheduleClipboardToPrimaryMirror();
        }

        if (this.menu.isOpen)
            this._updateMenu();
        this._emitChanged();
        return this._mirrorEnabled;
    }

    _snapshot() {
        const serialize = buf => ({
            empty: buf.isEmpty,
            secret: buf.isSecret,
            mirrored: buf.isMirrored,
            kind: buf.kind,
            mime_count: buf.mimeTypes.length,
            source_app: buf.sourceApp,
            age_secs: ageSeconds(buf.updatedAtUs),
        });

        return {
            mirror_enabled: this._mirrorEnabled,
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

        this._mirrorSwitch = new PopupMenu.PopupSwitchMenuItem(
            'Mirror Text  (C → P)',
            this._mirrorEnabled
        );
        this._mirrorSwitch.connect('toggled', (_item, state) => {
            this._setMirrorEnabled(Boolean(state), true);
        });
        this.menu.addMenuItem(this._mirrorSwitch);

        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());

        const clearClipItem = new PopupMenu.PopupMenuItem('Clear CLIPBOARD');
        clearClipItem.connect('activate', () => {
            this._cancelMirrorTimer();
            this._clearSelection(Meta.SelectionType.SELECTION_CLIPBOARD);
        });
        this.menu.addMenuItem(clearClipItem);

        const clearPrimItem = new PopupMenu.PopupMenuItem('Clear PRIMARY');
        clearPrimItem.connect('activate', () => {
            this._cancelMirrorTimer();
            this._clearSelection(Meta.SelectionType.SELECTION_PRIMARY);
        });
        this.menu.addMenuItem(clearPrimItem);

        const clearBothItem = new PopupMenu.PopupMenuItem('Clear Both Buffers');
        clearBothItem.connect('activate', () => {
            this._cancelMirrorTimer();
            this._clearSelection(Meta.SelectionType.SELECTION_CLIPBOARD);
            this._clearSelection(Meta.SelectionType.SELECTION_PRIMARY);
        });
        this.menu.addMenuItem(clearBothItem);

        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());

        this._privacyNote = new PopupMenu.PopupMenuItem('', {
            reactive: false,
            style_class: 'clipguard-privacy-note',
        });
        this._updatePrivacyNote();
        this.menu.addMenuItem(this._privacyNote);
    }

    _updatePrivacyNote() {
        if (!this._privacyNote)
            return;
        this._privacyNote.label.text = this._mirrorEnabled
            ? 'Mirroring text C → P — PRIMARY never overwrites C; secrets (🔒), files & images skipped'
            : 'Zero-read mode — clipboard contents are never read';
    }

    _readInitialMetadata() {
        this._refreshBufferMetadata('clipboard', Meta.SelectionType.SELECTION_CLIPBOARD, null, false, false);
        this._refreshBufferMetadata('primary', Meta.SelectionType.SELECTION_PRIMARY, null, false, false);
        this._updatePanel();
        this._updateMenu();

        if (this._mirrorEnabled) {
            const clipOk = isMirrorableText(this._state.clipboard, this._state.clipboard.mimeTypes);
            if (clipOk && !this._state.primary.isSecret)
                this._scheduleClipboardToPrimaryMirror();
        }
    }

    _refreshBufferMetadata(key, selectionType, selectionSource, isEvent, isMirroredWrite) {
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
            buf.isMirrored = false;
            buf.sourceApp = null;
            buf.updatedAtUs = null;
            if (this._mostRecent === key) {
                const other = key === 'clipboard' ? 'primary' : 'clipboard';
                this._mostRecent = this._state[other].isEmpty ? null : other;
            }
        } else if (isMirroredWrite) {
            buf.isMirrored = true;
            buf.sourceApp = this._pendingMirrorSourceApp || getFocusedAppName();
            buf.updatedAtUs = GLib.get_monotonic_time();
        } else if (isEvent) {
            buf.isMirrored = false;
            buf.sourceApp = getFocusedAppName();
            buf.updatedAtUs = GLib.get_monotonic_time();
            this._mostRecent = key;
        }

        return info;
    }

    _cancelMirrorTimer() {
        if (this._mirrorTimerId) {
            GLib.source_remove(this._mirrorTimerId);
            this._mirrorTimerId = 0;
        }
    }

    _scheduleClipboardToPrimaryMirror() {
        this._cancelMirrorTimer();
        if (!this._mirrorEnabled)
            return;

        const seq = this._mirrorSeq;
        this._mirrorTimerId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, MIRROR_DEBOUNCE_MS, () => {
            this._mirrorTimerId = 0;
            this._performClipboardToPrimaryMirror(seq);
            return GLib.SOURCE_REMOVE;
        });
    }

    _writeMirroredPrimary(text, originApp, seq) {
        if (this._destroyed || !this._mirrorEnabled || this._mirrorSeq !== seq)
            return;

        const liveClip = this._state.clipboard;
        const livePrim = this._state.primary;
        if (!isMirrorableText(liveClip, liveClip.mimeTypes) || livePrim.isSecret)
            return;

        this._expectingMirroredPrimary = true;
        this._suppressPrimaryMirrorEventUntilUs = GLib.get_monotonic_time() + MIRROR_SUPPRESS_US;
        this._pendingMirrorSourceApp = originApp || liveClip.sourceApp;
        St.Clipboard.get_default().set_text(St.ClipboardType.PRIMARY, text);
    }

    _performClipboardToPrimaryMirror(seq) {
        if (this._destroyed || !this._mirrorEnabled || this._mirrorSeq !== seq)
            return;

        const clipBuf = this._state.clipboard;
        const primBuf = this._state.primary;

        // Never read or overwrite a secret/password-manager buffer.
        if (!isMirrorableText(clipBuf, clipBuf.mimeTypes) || primBuf.isSecret)
            return;

        const originApp = clipBuf.sourceApp;
        const stClipboard = St.Clipboard.get_default();

        stClipboard.get_text(St.ClipboardType.CLIPBOARD, (_cb, clipText) => {
            if (this._destroyed || !this._mirrorEnabled || this._mirrorSeq !== seq)
                return;
            if (typeof clipText !== 'string' || clipText.length === 0 || clipText.length > MAX_MIRROR_CHARS)
                return;

            // Re-check MIME safety in case selection changed while async transfer ran.
            const liveClip = this._state.clipboard;
            const livePrim = this._state.primary;
            if (!isMirrorableText(liveClip, liveClip.mimeTypes) || livePrim.isSecret)
                return;

            // If PRIMARY already holds mirrorable text (e.g. user highlighted text in a
            // browser and then pressed Ctrl+C), compare before calling set_text(PRIMARY)
            // so we don't steal PRIMARY ownership or send Wayland selection-cancelled.
            if (!livePrim.isEmpty && isMirrorableText(livePrim, livePrim.mimeTypes)) {
                stClipboard.get_text(St.ClipboardType.PRIMARY, (_primCb, primText) => {
                    if (this._destroyed || !this._mirrorEnabled || this._mirrorSeq !== seq)
                        return;
                    if (primText === clipText)
                        return;
                    this._writeMirroredPrimary(clipText, originApp, seq);
                });
                return;
            }

            this._writeMirroredPrimary(clipText, originApp, seq);
        });
    }

    _onOwnerChanged(selectionType, selectionSource) {
        let key;
        if (selectionType === Meta.SelectionType.SELECTION_CLIPBOARD)
            key = 'clipboard';
        else if (selectionType === Meta.SelectionType.SELECTION_PRIMARY)
            key = 'primary';
        else
            return;

        const nowUs = GLib.get_monotonic_time();
        const suppressed = key === 'primary' && (
            this._expectingMirroredPrimary || nowUs < this._suppressPrimaryMirrorEventUntilUs
        );

        const info = this._refreshBufferMetadata(
            key,
            selectionType,
            selectionSource,
            true,
            suppressed
        );

        if (suppressed && !info.isEmpty) {
            this._expectingMirroredPrimary = false;
            this._pendingMirrorSourceApp = null;
        } else if (!suppressed) {
            // Invalidate any in-flight async mirror read and cancel pending timers.
            // Note: PRIMARY changes NEVER mirror back to CLIPBOARD; if PRIMARY fires
            // right after CLIPBOARD (e.g. dual-copy terminal), cancelling the timer
            // avoids clobbering the app's native PRIMARY ownership.
            this._mirrorSeq++;
            this._cancelMirrorTimer();

            if (
                key === 'clipboard' &&
                this._mirrorEnabled &&
                isMirrorableText(info, this._state.clipboard.mimeTypes)
            ) {
                const primBuf = this._state.primary;
                const nativeDualCopy = !primBuf.isEmpty &&
                    !primBuf.isMirrored &&
                    primBuf.updatedAtUs !== null &&
                    (nowUs - primBuf.updatedAtUs) < DUAL_COPY_COALESCE_US;

                if (!nativeDualCopy && !primBuf.isSecret)
                    this._scheduleClipboardToPrimaryMirror();
            }
        }

        this._updatePanel();
        if (this.menu.isOpen)
            this._updateMenu();
        this._emitChanged();
    }

    _clearSelection(selectionType) {
        const key = selectionType === Meta.SelectionType.SELECTION_CLIPBOARD ? 'clipboard' : 'primary';
        const buf = this._state[key];

        this._mirrorSeq++;
        if (key === 'primary') {
            this._suppressPrimaryMirrorEventUntilUs = GLib.get_monotonic_time() + MIRROR_SUPPRESS_US;
            this._expectingMirroredPrimary = false;
        }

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
        if (this._mirrorIcon)
            this._mirrorIcon.visible = this._mirrorEnabled;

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
        if (buf.isMirrored) {
            parts.push(buf.sourceApp ? `mirrored from ${buf.sourceApp}` : 'mirrored');
        } else if (buf.sourceApp) {
            parts.push(`from ${buf.sourceApp}`);
        }
        if (buf.updatedAtUs !== null)
            parts.push(formatAge(buf.updatedAtUs));
        if (isRecent)
            parts.unshift('★ Latest');
        return parts.join('  •  ');
    }

    _updateMenu() {
        if (this._mirrorSwitch && this._mirrorSwitch.state !== this._mirrorEnabled)
            this._mirrorSwitch.setToggleState(this._mirrorEnabled);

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
        this._destroyed = true;
        this._cancelMirrorTimer();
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
