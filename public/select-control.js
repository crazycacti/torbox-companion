(() => {
    if (!HTMLElement.prototype.showPopover || customElements.get('torbox-select')) return;

    const template = document.createElement('template');
    template.innerHTML = `
        <style>
            :host { display: block; min-inline-size: 0; }
            [hidden] { display: none !important; }
            .trigger, .list { font: inherit; color: var(--text-primary, #f5f5f5); }
            .trigger, .option { -webkit-tap-highlight-color: transparent; }
            .trigger {
                display: flex; align-items: center; justify-content: space-between; gap: .75rem;
                inline-size: 100%; min-block-size: 2.75rem; padding: .5rem .8rem;
                border: 1px solid var(--border-primary, #444); border-radius: .625rem;
                background: var(--bg-tertiary, #242424); text-align: start; cursor: pointer;
            }
            .trigger:hover:not(:disabled), .trigger[aria-expanded="true"] { border-color: var(--accent-primary, #4888ee); }
            .trigger:focus-visible { outline: 2px solid var(--accent-primary, #4888ee); outline-offset: 2px; }
            .trigger:disabled { opacity: .6; cursor: not-allowed; }
            .value { min-inline-size: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
            .chevron { flex: none; color: var(--text-secondary, #aaa); }
            .trigger[aria-expanded="true"] .chevron { transform: rotate(180deg); }
            .list {
                position: fixed; inset: 0 auto auto 0; box-sizing: border-box; margin: 0; padding: .3rem;
                border: 1px solid var(--border-primary, #444); border-radius: .75rem;
                background: var(--bg-secondary, #171717); box-shadow: 0 .625rem 1.5rem rgb(0 0 0 / .25);
                overflow-y: auto; overscroll-behavior: contain; touch-action: pan-y;
            }
            .option {
                display: flex; align-items: center; justify-content: space-between; gap: .75rem;
                box-sizing: border-box; min-block-size: 2.75rem; padding: .5rem .65rem; border-radius: .45rem;
                overflow-wrap: anywhere; line-height: 1.35; cursor: pointer;
            }
            .option:hover:not([aria-disabled="true"]), .option[data-active] { background: var(--bg-tertiary, #242424); }
            .option[data-active] { outline: 1px solid var(--accent-primary, #4888ee); outline-offset: -1px; }
            .option[aria-selected="true"] { font-weight: 600; color: var(--text-accent, #7eb2ff); }
            .option[aria-disabled="true"] { opacity: .55; cursor: not-allowed; }
            .check { flex: none; color: var(--accent-primary, #4888ee); }
            .group-title { padding: .55rem .65rem .25rem; color: var(--text-secondary, #aaa); font-size: .8em; }
            .group + .group { border-top: 1px solid var(--border-secondary, #333); }
        </style>
        <slot></slot>
        <button class="trigger" type="button" role="combobox" aria-haspopup="listbox"
            aria-expanded="false" aria-controls="options" popovertarget="options" hidden>
            <span class="value"></span>
            <svg class="chevron" width="16" height="16" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                <path d="m4 6 4 4 4-4" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>
            </svg>
        </button>
        <div id="options" class="list" role="listbox" popover="auto"></div>
    `;

    let nextId = 0;
    class TorboxSelect extends HTMLElement {
        #trigger;
        #list;
        #select;
        #observer;
        #positionListeners;
        #positionFrame;
        #id = ++nextId;
        #rows = [];
        #active = -1;
        #query = '';
        #lastKeyTime = 0;

        constructor() {
            super();
            const root = this.attachShadow({ mode: 'open' });
            root.append(template.content.cloneNode(true));
            this.#trigger = root.querySelector('.trigger');
            this.#list = root.querySelector('.list');
            this.#observer = new MutationObserver(changes => this.sync(
                changes.some(change => change.type === 'childList' || change.attributeName === 'data-value'),
            ));
            this.addEventListener('change', () => this.sync());
            this.#trigger.addEventListener('keydown', event => this.#handleKey(event));
            this.#list.addEventListener('click', event => {
                const row = event.target.closest('[data-index]');
                if (row) this.#choose(Number(row.dataset.index));
            });
            this.#list.addEventListener('beforetoggle', event => this.#onToggle(event));
            this.#list.addEventListener('toggle', () => {
                if (this.#isOpen()) this.#highlight(this.#active);
            });
        }

        connectedCallback() {
            this.#observer.observe(this, {
                subtree: true, childList: true, characterData: true, attributes: true,
                attributeFilter: ['data-value', 'aria-label', 'disabled', 'hidden', 'label', 'selected', 'value'],
            });
            this.sync(true);
        }

        disconnectedCallback() {
            this.#observer.disconnect();
            this.#stopPositioning();
        }

        sync(reflectValue = false) {
            const select = this.querySelector(':scope > select');
            if (!select || select.multiple || select.size > 1) return;
            this.#select = select;
            if (reflectValue && select.dataset.value !== undefined && select.value !== select.dataset.value
                && [...select.options].some(option => option.value === select.dataset.value)) {
                select.value = select.dataset.value;
            }
            const label = select.getAttribute('aria-label') || select.labels?.[0]?.textContent.trim() || 'Select an option';
            this.#trigger.setAttribute('aria-label', label);
            this.#list.setAttribute('aria-label', label);
            this.#trigger.querySelector('.value').textContent = select.selectedOptions[0]?.label || 'Select an option';
            this.#trigger.disabled = select.disabled;
            this.#trigger.hidden = false;
            this.shadowRoot.querySelector('slot').hidden = true;
            if (this.#isOpen()) {
                if (select.disabled) this.#close();
                else this.#renderOptions(this.#rows[this.#active]?.option);
            }
        }

        #isOpen() {
            return this.#list.matches(':popover-open');
        }

        #close() {
            if (this.#isOpen()) this.#list.hidePopover();
        }

        #renderOptions(previous) {
            this.#rows = [];
            const items = document.createDocumentFragment();
            for (const child of this.#select.children) {
                if (child.hidden) continue;
                if (child instanceof HTMLOptGroupElement) {
                    const group = document.createElement('div');
                    group.className = 'group';
                    group.setAttribute('role', 'group');
                    group.setAttribute('aria-label', child.label);
                    const title = document.createElement('div');
                    title.className = 'group-title';
                    title.setAttribute('aria-hidden', 'true');
                    title.textContent = child.label;
                    group.append(title);
                    for (const option of child.children) this.#appendOption(group, option, child.disabled);
                    items.append(group);
                } else {
                    this.#appendOption(items, child, false);
                }
            }
            this.#list.replaceChildren(items);
            const active = this.#rows.findIndex(row => !row.disabled && row.option === previous);
            const selected = this.#rows.findIndex(row => !row.disabled && row.option.selected);
            this.#highlight(active >= 0 ? active : selected >= 0 ? selected : this.#rows.findIndex(row => !row.disabled));
        }

        #appendOption(parent, option, groupDisabled) {
            if (!(option instanceof HTMLOptionElement) || option.hidden) return;
            const index = this.#rows.length;
            const element = document.createElement('div');
            const disabled = groupDisabled || option.disabled;
            this.#rows.push({ element, option, disabled });
            element.id = 'torbox-option-' + this.#id + '-' + index;
            element.className = 'option';
            element.dataset.index = index;
            element.setAttribute('role', 'option');
            element.setAttribute('aria-selected', String(option.selected));
            element.setAttribute('aria-disabled', String(disabled));
            element.textContent = option.label;
            if (option.selected) {
                const check = document.createElement('span');
                check.className = 'check';
                check.setAttribute('aria-hidden', 'true');
                check.textContent = '✓';
                element.append(check);
            }
            parent.append(element);
        }

        #highlight(index) {
            this.#rows[this.#active]?.element.removeAttribute('data-active');
            this.#active = index;
            this.#trigger.removeAttribute('aria-activedescendant');
            const row = this.#rows[index]?.element;
            if (!row) return;
            row.setAttribute('data-active', '');
            this.#trigger.setAttribute('aria-activedescendant', row.id);
            if (!this.#isOpen()) return;
            const rect = row.getBoundingClientRect();
            const list = this.#list.getBoundingClientRect();
            if (rect.top < list.top) this.#list.scrollTop -= list.top - rect.top;
            if (rect.bottom > list.bottom) this.#list.scrollTop += rect.bottom - list.bottom;
        }

        #choose(index) {
            const row = this.#rows[index];
            if (!row || row.disabled) return;
            const select = this.#select;
            if (!row.option.selected) {
                row.option.selected = true;
                select.dispatchEvent(new Event('input', { bubbles: true }));
                select.dispatchEvent(new Event('change', { bubbles: true }));
            }
            this.#close();
        }

        #onToggle(event) {
            this.#stopPositioning();
            const opening = event.newState === 'open';
            this.#trigger.setAttribute('aria-expanded', String(opening));
            if (!opening) {
                this.#trigger.removeAttribute('aria-activedescendant');
                this.#query = '';
                return;
            }
            this.#renderOptions();
            this.#position();

            this.#positionListeners = new AbortController();
            const signal = this.#positionListeners.signal;
            window.addEventListener('resize', () => this.#schedulePosition(), { signal });
            window.visualViewport?.addEventListener('resize', () => this.#schedulePosition(), { signal });
            window.addEventListener('scroll', event => {
                if (event.composedPath().includes(this)) return;
                const target = event.target;
                if (target instanceof HTMLElement && !target.contains(this)) return;
                this.#schedulePosition(target);
            }, { capture: true, passive: true, signal });
        }

        #stopPositioning() {
            this.#positionListeners?.abort();
            if (this.#positionFrame != null) {
                cancelAnimationFrame(this.#positionFrame);
                this.#positionFrame = null;
            }
        }

        #schedulePosition(scroller) {
            if (this.#positionFrame != null) return;
            this.#positionFrame = requestAnimationFrame(() => {
                this.#positionFrame = null;
                const trigger = this.#trigger.getBoundingClientRect();
                if (scroller instanceof HTMLElement) {
                    const clip = scroller.getBoundingClientRect();
                    if (trigger.bottom <= clip.top || trigger.top >= clip.bottom) {
                        this.#close();
                        return;
                    }
                }
                this.#position(trigger);
            });
        }

        #position(trigger = this.#trigger.getBoundingClientRect()) {
            const viewport = window.visualViewport;
            const x = viewport?.offsetLeft || 0;
            const y = viewport?.offsetTop || 0;
            const width = viewport?.width || document.documentElement.clientWidth;
            const height = viewport?.height || document.documentElement.clientHeight;
            const gap = 6;
            const edge = 8;
            const above = trigger.top - y - gap - edge;
            const below = y + height - trigger.bottom - gap - edge;
            const openBelow = below >= 220 || below >= above;
            const listWidth = Math.min(Math.max(210, trigger.width), width - 2 * edge);
            const left = Math.max(x + edge, Math.min(trigger.left, x + width - edge - listWidth));
            const position = openBelow ? trigger.bottom + gap : trigger.top - gap;
            const widthStyle = listWidth + 'px';
            const heightStyle = Math.max(0, Math.min(360, openBelow ? below : above)) + 'px';
            const style = this.#list.style;
            if (style.width !== widthStyle) style.width = widthStyle;
            if (style.maxHeight !== heightStyle) style.maxHeight = heightStyle;
            style.transform = 'translate(' + left + 'px,' + position + 'px)' + (openBelow ? '' : ' translateY(-100%)');
        }

        #handleKey(event) {
            const { key } = event;
            const open = this.#isOpen();
            if (key === 'Tab') {
                if (open) {
                    this.#choose(this.#active);
                    this.#close();
                }
                return;
            }
            if (key === 'Escape' && !open) return;
            const typeahead = key.length === 1 && key !== ' ' && !event.ctrlKey && !event.metaKey && !event.altKey;
            if (!typeahead && !['Escape', 'Enter', ' ', 'ArrowDown', 'ArrowUp', 'Home', 'End'].includes(key)) return;
            event.preventDefault();
            event.stopPropagation();

            if (key === 'Escape') {
                this.#close();
                return;
            }
            if (!open) this.#list.showPopover();
            if (key === ' ' || key === 'Enter') {
                if (open) this.#choose(this.#active);
                return;
            }

            const eligible = this.#rows.map((_, i) => i).filter(i => !this.#rows[i].disabled);
            const current = eligible.indexOf(this.#active);
            if (typeahead) {
                const now = performance.now();
                this.#query = (now - this.#lastKeyTime < 650 ? this.#query : '') + key.toLocaleLowerCase();
                this.#lastKeyTime = now;
                const match = eligible.find(i => this.#rows[i].option.label.toLocaleLowerCase().startsWith(this.#query));
                if (match !== undefined) this.#highlight(match);
            } else if (key === 'Home' || key === 'End') {
                this.#highlight((key === 'Home' ? eligible[0] : eligible.at(-1)) ?? -1);
            } else if (open) {
                const next = key === 'ArrowDown' ? current + 1 : current - 1;
                this.#highlight(eligible[Math.max(0, Math.min(next, eligible.length - 1))] ?? -1);
            }
        }
    }

    customElements.define('torbox-select', TorboxSelect);
})();
