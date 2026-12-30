use super::*;

pub(super) unsafe fn browser(h: HWND, state: &mut State) {
    let list = GetDlgItem(h, 17);
    SendMessageW(list, WM_SETREDRAW, 0, 0);
    SendMessageW(list, LB_RESETCONTENT, 0, 0);
    state.browser.clear();
    for g in 0..GROUPS.len() {
        state.browser.push((g, None));
        if state.expanded[g] {
            state
                .browser
                .extend(state.facets[g].iter().cloned().map(|v| (g, Some(v))));
        }
    }
    for _ in &state.browser {
        SendMessageW(list, LB_ADDSTRING, 0, 0);
    }
    SendMessageW(list, WM_SETREDRAW, 1, 0);
    InvalidateRect(list, null(), 1);
}

pub(super) unsafe fn update_column_headers(list: HWND, sort: usize, desc: bool) {
    for (i, (label, _)) in COLUMNS.iter().enumerate() {
        let text = if i == sort {
            format!("{label} {}", if desc { "▼" } else { "▲" })
        } else {
            (*label).to_string()
        };
        let mut wtext = wide(&text);
        let col = LVCOLUMNW {
            mask: LVCF_TEXT,
            pszText: wtext.as_mut_ptr(),
            ..Default::default()
        };
        SendMessageW(list, LVM_SETCOLUMNW, i, (&raw const col) as isize);
    }
}

pub(super) unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_CLOSE => {
            let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *const State;
            if !ptr.is_null() && (*ptr).jobs > 0 {
                SetWindowTextW(
                    GetDlgItem(h, 12),
                    w!("Please wait for the current jobs to finish."),
                );
            } else {
                DestroyWindow(h);
            }
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        WM_DROPFILES => {
            PostMessageW(h, ACTION, ACT_DROPFILES, w as isize);
            0
        }
        WM_TIMER => {
            if w == TIMER_PREPARE {
                KillTimer(h, TIMER_PREPARE);
                PostMessageW(h, ACTION, ACT_PREPARE, 0);
            }
            0
        }
        WM_SIZE => {
            let width = l as i32 & 65535;
            let height = (l >> 16) as i32 & 65535;
            layout(h, width, height);
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint_window(h);
            0
        }
        WM_DPICHANGED => {
            let old = dpi();
            let fonts = set_dpi(w as u32 & 65535);
            for id in 1..=21 {
                let face = if matches!(id, 12 | 21) { SMALL } else { UI };
                SendMessageW(GetDlgItem(h, id), WM_SETFONT, font(face) as usize, 0);
            }
            delete_fonts(fonts);
            size_lists(h, Some(old));
            let r = &*(l as *const RECT);
            SetWindowPos(
                h,
                null_mut(),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            PostMessageW(h, ACTION, ACT_DPI, 0);
            0
        }
        WM_GETMINMAXINFO => {
            (*(l as *mut MINMAXINFO)).ptMinTrackSize = POINT {
                x: px(560),
                y: px(410),
            };
            0
        }
        WM_MEASUREITEM => {
            (*(l as *mut MEASUREITEMSTRUCT)).itemHeight = px(30) as u32;
            1
        }
        WM_DRAWITEM => {
            let state = GetWindowLongPtrW(h, GWLP_USERDATA) as *const State;
            if !state.is_null() {
                draw(&*(l as *const DRAWITEMSTRUCT), &*state);
            }
            1
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let dc = w as HDC;
            let color = if m == WM_CTLCOLOREDIT { paper() } else { bg() };
            let status = m == WM_CTLCOLORSTATIC;
            SetTextColor(dc, if status { muted() } else { ink() });
            SetBkColor(dc, color);
            SetDCBrushColor(dc, color);
            GetStockObject(DC_BRUSH) as isize
        }
        WM_COMMAND => {
            let id = w & 65535;
            if id == 10 && matches!((w >> 16) as u32, EN_SETFOCUS | EN_KILLFOCUS) {
                InvalidateRect(h, null(), 0);
            }
            if id == 10 && w >> 16 == EN_CHANGE as usize {
                InvalidateRect(GetDlgItem(h, 15), null(), 0);
            }
            if match id {
                10 => w >> 16 == EN_CHANGE as usize,
                17 => w >> 16 == LBN_SELCHANGE as usize,
                _ => w >> 16 == 0,
            } {
                PostMessageW(h, ACTION, id, 0);
            }
            0
        }
        WM_NOTIFY => {
            let hdr = &*(l as *const NMHDR);
            if hdr.idFrom == 11 {
                match hdr.code {
                    LVN_ITEMCHANGED | LVN_ODSTATECHANGED => {
                        PostMessageW(h, ACTION, ACT_SEL_CHANGED, 0);
                    }
                    NM_RCLICK => {
                        PostMessageW(h, ACTION, ACT_CONTEXT_MENU, 0);
                    }
                    NM_CUSTOMDRAW => {
                        let d = &*(l as *const NMLVCUSTOMDRAW);
                        match d.nmcd.dwDrawStage {
                            CDDS_PREPAINT => return CDRF_NOTIFYITEMDRAW as isize,
                            CDDS_ITEMPREPAINT => {
                                let state = GetWindowLongPtrW(h, GWLP_USERDATA) as *const State;
                                if !state.is_null() {
                                    draw_row(hdr.hwndFrom, d.nmcd.hdc, d.nmcd.dwItemSpec, &*state);
                                }
                                return CDRF_SKIPDEFAULT as isize;
                            }
                            _ => {}
                        }
                    }
                    NM_DBLCLK | NM_RETURN => {
                        PostMessageW(h, ACTION, ACT_VIEW, 0);
                    }
                    LVN_COLUMNCLICK => {
                        PostMessageW(
                            h,
                            ACTION,
                            ACT_SORT,
                            (*(l as *const NMLISTVIEW)).iSubItem as isize,
                        );
                    }
                    LVN_GETDISPINFOW => {
                        let item = &mut (*(l as *mut NMLVDISPINFOW)).item;
                        let state = GetWindowLongPtrW(h, GWLP_USERDATA) as *const State;
                        if state.is_null() || item.cchTextMax <= 0 || item.pszText.is_null() {
                            return 0;
                        }
                        let state = &*state;
                        if let Some(&idx) = state.indices.get(item.iItem as usize) {
                            let r = &state.rows[idx];
                            let s = cell(r, item.iSubItem as usize);
                            let out = std::slice::from_raw_parts_mut(
                                item.pszText,
                                item.cchTextMax as usize,
                            );
                            let mut i = 0;
                            for c in s.encode_utf16().take(out.len() - 1) {
                                out[i] = c;
                                i += 1
                            }
                            out[i] = 0;
                        }
                    }
                    _ => {}
                }
            }
            0
        }
        _ => DefWindowProcW(h, m, w, l),
    }
}
