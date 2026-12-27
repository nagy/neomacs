;;; mouse-autoselect-window-gui.el --- Observe window autoselection -*- lexical-binding: t -*-

;; Shared with GNU Emacs: two side-by-side windows, selected window reported
;; to the test harness. Pointer motion comes from the native X11 backend.

(require 'json)
(setq inhibit-startup-screen t
      initial-scratch-message nil)
(menu-bar-mode -1)
(tool-bar-mode -1)

(defvar neomacs-autoselect-directory (getenv "NEOMACS_GUI_AUTOSELECT_CONTROL"))
(defvar neomacs-autoselect-ready nil)

(defun neomacs-autoselect-state ()
  `((pid . ,(emacs-pid))
    (ready . ,(and neomacs-autoselect-ready t))
    (selected . ,(buffer-name (window-buffer (selected-window))))
    (width . ,(frame-pixel-width))
    (height . ,(frame-pixel-height))))

(defun neomacs-autoselect-observe ()
  (let ((pending (expand-file-name "state.pending" neomacs-autoselect-directory))
        (final (expand-file-name "state.json" neomacs-autoselect-directory)))
    (with-temp-file pending
      (insert (json-encode (neomacs-autoselect-state))))
    (rename-file pending final t)))

(defun neomacs-autoselect-tick ()
  (condition-case err
      (progn
        (neomacs-autoselect-observe)
        (when (file-exists-p
               (expand-file-name "stop" neomacs-autoselect-directory))
          (kill-emacs 0)))
    (error
     (message "Mouse autoselect fixture failed: %S" err)
     (kill-emacs 1))))

(defun neomacs-autoselect-start ()
  (condition-case err
      (progn
        (delete-other-windows)
        (switch-to-buffer (get-buffer-create "*LEFT*"))
        (let ((left (selected-window))
              (right (split-window-right)))
          (select-window right)
          (switch-to-buffer (get-buffer-create "*RIGHT*"))
          (select-window left))
        (setq mouse-autoselect-window t
              focus-follows-mouse t
              neomacs-autoselect-ready t)
        (neomacs-autoselect-tick)
        (run-at-time 0.05 0.05 #'neomacs-autoselect-tick))
    (error
     (message "Mouse autoselect fixture start failed: %S" err)
     (kill-emacs 1))))

(run-at-time 0.2 nil #'neomacs-autoselect-start)
