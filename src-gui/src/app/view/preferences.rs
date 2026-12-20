#![allow(unused_imports, clippy::all)]

use crate::app::App;
use crate::dom::{el, Dom};
use crate::icons;
use crate::style::selector::{CHECKED, HAS_CHECKED};

impl App {
    pub(crate) fn view_telemetry_modal(&mut self, dom: &mut Dom<'_>) {
        dom.el(self.ui.el("div.modal.hidden#telemetry-modal"), |dom| {
            if dom.button(el("div.modal__backdrop"), |dom| {
                let _ = &dom;
            }).clicked() {
                self.click("telemetry-modal>modal__backdrop");
            }
            dom.hit(el("div.modal__content.telemetry-modal-content"), egui::Sense::CLICK, |dom| {
                dom.el(self.ui.el("h3.modal__title#telemetry-modal-title"), |dom| {
                    dom.icon_with(el("svg.modal__title-icon").size(20.0, 20.0), icons::BAR_CHART, 2.0, true);
                    dom.el(el("span"), |dom| {
                        dom.text(self.t("modals.telemetry.title"));
                    });
                });
                dom.el(el("p.telemetry-modal__lead"), |dom| {
                    self.html_key("modals.telemetry.lead", dom);
                });
                dom.el(el("div.telemetry-modal__list"), |dom| {
                    dom.el(el("div.telemetry-modal__col.telemetry-modal__col--collect"), |dom| {
                        dom.el(el("h4"), |dom| {
                            dom.icon_with(el("svg"), icons::CHECK_CIRCLE, 2.0, true);
                            dom.el(el("span"), |dom| {
                                dom.text(self.t("modals.telemetry.collectTitle"));
                            });
                        });
                        dom.el(el("ul"), |dom| {
                            dom.el(el("li"), |dom| {
                                dom.text(self.t("modals.telemetry.collectItem1"));
                            });
                            dom.el(el("li"), |dom| {
                                dom.text(self.t("modals.telemetry.collectItem2"));
                            });
                            dom.el(el("li"), |dom| {
                                dom.text(self.t("modals.telemetry.collectItem3"));
                            });
                            dom.el(el("li"), |dom| {
                                dom.text(self.t("modals.telemetry.collectItem4"));
                            });
                            dom.el(el("li"), |dom| {
                                dom.text(self.t("modals.telemetry.collectItem5"));
                            });
                        });
                    });
                    dom.el(el("div.telemetry-modal__col.telemetry-modal__col--never"), |dom| {
                        dom.el(el("h4"), |dom| {
                            dom.icon_with(el("svg"), icons::SHIELD_OFF, 2.0, true);
                            dom.el(el("span"), |dom| {
                                dom.text(self.t("modals.telemetry.neverTitle"));
                            });
                        });
                        dom.el(el("ul"), |dom| {
                            dom.el(el("li"), |dom| {
                                dom.text(self.t("modals.telemetry.neverItem1"));
                            });
                            dom.el(el("li"), |dom| {
                                self.html_key("modals.telemetry.neverItem2", dom);
                            });
                            dom.el(el("li"), |dom| {
                                dom.text(self.t("modals.telemetry.neverItem3"));
                            });
                            dom.el(el("li"), |dom| {
                                dom.text(self.t("modals.telemetry.neverItem4"));
                            });
                        });
                    });
                });
                dom.el(el("p.dd-path__hint"), |dom| {
                    dom.text(self.t("modals.telemetry.hint"));
                });
                dom.el(el("div.modal__actions"), |dom| {
                    if dom.button(self.ui.el("button.btn.btn--outline#btn-telemetry-decline"), |dom| {
                        self.label("btn-telemetry-decline", "modals.telemetry.decline", dom);
                    }).clicked() {
                        self.click("btn-telemetry-decline");
                    }
                    if dom.button(self.ui.el("button.btn.btn--outline#btn-telemetry-basic"), |dom| {
                        self.label("btn-telemetry-basic", "modals.telemetry.basic", dom);
                    }).clicked() {
                        self.click("btn-telemetry-basic");
                    }
                    if dom.button(self.ui.el("button.btn.btn--primary#btn-telemetry-accept"), |dom| {
                        self.label("btn-telemetry-accept", "modals.telemetry.accept", dom);
                    }).clicked() {
                        self.click("btn-telemetry-accept");
                    }
                });
            });
        });
    }

    pub(crate) fn view_behavior_modal(&mut self, dom: &mut Dom<'_>) {
        dom.el(self.ui.el("div.modal.hidden#behavior-modal"), |dom| {
            if dom.button(el("div.modal__backdrop"), |dom| {
                let _ = &dom;
            }).clicked() {
                self.click("behavior-modal>modal__backdrop");
            }
            dom.hit(el("div.modal__content.telemetry-modal-content.behavior-modal-content"), egui::Sense::CLICK, |dom| {
                dom.el(self.ui.el("h3.modal__title#behavior-modal-title"), |dom| {
                    dom.icon_with(el("svg.modal__title-icon").size(20.0, 20.0), icons::POINTER, 2.0, true);
                    dom.el(el("span"), |dom| {
                        dom.text(self.t("modals.behavior.title"));
                    });
                });
                dom.el(el("p.telemetry-modal__lead"), |dom| {
                    dom.text(self.t("modals.behavior.lead"));
                });
                dom.el(el("div.telemetry-modal__list"), |dom| {
                    dom.el(el("div.telemetry-modal__col.telemetry-modal__col--collect"), |dom| {
                        dom.el(el("h4"), |dom| {
                            dom.icon_with(el("svg"), icons::CHECK_CIRCLE, 2.0, true);
                            dom.el(el("span"), |dom| {
                                dom.text(self.t("modals.telemetry.collectTitle"));
                            });
                        });
                        dom.el(el("ul"), |dom| {
                            dom.el(el("li"), |dom| {
                                dom.text(self.t("modals.behavior.item1"));
                            });
                            dom.el(el("li"), |dom| {
                                dom.text(self.t("modals.behavior.item2"));
                            });
                            dom.el(el("li"), |dom| {
                                dom.text(self.t("modals.behavior.item3"));
                            });
                            dom.el(el("li"), |dom| {
                                dom.text(self.t("modals.behavior.item4"));
                            });
                        });
                    });
                    dom.el(el("div.telemetry-modal__col.telemetry-modal__col--never"), |dom| {
                        dom.el(el("h4"), |dom| {
                            dom.icon_with(el("svg"), icons::SHIELD_OFF, 2.0, true);
                            dom.el(el("span"), |dom| {
                                dom.text(self.t("modals.telemetry.neverTitle"));
                            });
                        });
                        dom.el(el("ul"), |dom| {
                            dom.el(el("li"), |dom| {
                                dom.text(self.t("modals.behavior.never1"));
                            });
                            dom.el(el("li"), |dom| {
                                dom.text(self.t("modals.behavior.never2"));
                            });
                        });
                    });
                });
                dom.el(el("p.dd-path__hint.behavior-modal__hint"), |dom| {
                    dom.text(self.t("modals.behavior.hint"));
                });
                dom.el(el("div.modal__actions"), |dom| {
                    if dom.button(self.ui.el("button.btn.btn--outline#btn-behavior-decline"), |dom| {
                        self.label("btn-behavior-decline", "modals.behavior.decline", dom);
                    }).clicked() {
                        self.click("btn-behavior-decline");
                    }
                    if dom.button(self.ui.el("button.btn.btn--primary#btn-behavior-accept"), |dom| {
                        self.label("btn-behavior-accept", "modals.behavior.accept", dom);
                    }).clicked() {
                        self.click("btn-behavior-accept");
                    }
                });
            });
        });
    }

    pub(crate) fn view_bug_report_modal(&mut self, dom: &mut Dom<'_>) {
        dom.el(self.ui.el("div.modal.hidden#bug-report-modal"), |dom| {
            if dom.button(el("div.modal__backdrop"), |dom| {
                let _ = &dom;
            }).clicked() {
                self.click("bug-report-modal>modal__backdrop");
            }
            dom.hit(el("div.modal__content.bug-report"), egui::Sense::CLICK, |dom| {
                dom.el(self.ui.el("h3.modal__title#bug-report-title"), |dom| {
                    dom.el(el("span.modal__title-icon"), |dom| {
                        dom.icon_with(el("svg").size(16.0, 16.0), icons::BUG, 2.0, true);
                    });
                    dom.el(el("span"), |dom| {
                        dom.text(self.t("bugReport.title"));
                    });
                });
                dom.el(el("p.bug-report__intro"), |dom| {
                    dom.text(self.t("bugReport.intro"));
                });
                dom.el(el("div.bug-report__fields"), |dom| {
                    dom.el(el("label.bug-report__field"), |dom| {
                        dom.el(el("span.settings-row__label"), |dom| {
                            dom.text(self.t("bugReport.summary"));
                        });
                        {
                            let element = self.ui.el("input.dd-path__input.bug-report__input#bug-title[type=text]");
                            let placeholder = self.ui.attr("bug-title", "placeholder").map(str::to_string).unwrap_or_else(|| self.t("bugReport.summaryPlaceholder").to_string());
                            let response = dom.input_with(element, self.ui.value_mut("bug-title"), &placeholder, false);
                            self.input_events("bug-title", &response);
                        }
                    });
                    dom.el(el("label.bug-report__field"), |dom| {
                        dom.el(el("span.settings-row__label"), |dom| {
                            dom.text(self.t("bugReport.what"));
                        });
                        {
                            let element = self.ui.el("textarea.dd-path__input.bug-report__input#bug-what");
                            let placeholder = self.t("bugReport.whatPlaceholder").to_string();
                            let response = dom.textarea(element, self.ui.value_mut("bug-what"), &placeholder, 3);
                            self.input_events("bug-what", &response);
                        }
                    });
                    dom.el(el("label.bug-report__field"), |dom| {
                        dom.el(el("span.settings-row__label"), |dom| {
                            dom.text(self.t("bugReport.steps"));
                        });
                        {
                            let element = self.ui.el("textarea.dd-path__input.bug-report__input#bug-steps");
                            let placeholder = self.t("bugReport.stepsPlaceholder").to_string();
                            let response = dom.textarea(element, self.ui.value_mut("bug-steps"), &placeholder, 2);
                            self.input_events("bug-steps", &response);
                        }
                    });
                    dom.el(el("label.bug-report__field"), |dom| {
                        dom.el(el("span.settings-row__label"), |dom| {
                            dom.text(self.t("bugReport.expected"));
                        });
                        {
                            let element = self.ui.el("textarea.dd-path__input.bug-report__input#bug-expected");
                            let placeholder = String::new();
                            let response = dom.textarea(element, self.ui.value_mut("bug-expected"), &placeholder, 2);
                            self.input_events("bug-expected", &response);
                        }
                    });
                    dom.el(self.ui.el_as("settings-group-1", "div.settings-group"), |dom| {
                        if dom.button(self.ui.el_as("settings-row-1", "label.settings-row[for=bug-include-diag]").state(HAS_CHECKED, self.ui.checked("bug-include-diag")), |dom| {
                            dom.el(el("span.settings-row__text"), |dom| {
                                dom.el(el("span.settings-row__label"), |dom| {
                                    dom.text(self.t("bugReport.includeDiag"));
                                });
                                dom.el(self.ui.el("span.settings-row__hint#bug-diag-preview"), |dom| {
                                    self.fill("bug-diag-preview", dom);
                                });
                            });
                            dom.el(el("span.toggle-switch"), |dom| {
                                dom.empty(self.ui.el("input#bug-include-diag[type=checkbox]").state(CHECKED, self.ui.checked("bug-include-diag")));
                                dom.empty(el("span.toggle-switch__slider"));
                            });
                        }).clicked() {
                            self.toggle("bug-include-diag");
                        }
                        if dom.button(self.ui.el_as("settings-row-2", "label.settings-row[for=bug-include-log]").state(HAS_CHECKED, self.ui.checked("bug-include-log")), |dom| {
                            dom.el(el("span.settings-row__text"), |dom| {
                                dom.el(el("span.settings-row__label"), |dom| {
                                    dom.text(self.t("bugReport.includeLog"));
                                });
                                dom.el(el("span.settings-row__hint"), |dom| {
                                    dom.text(self.t("bugReport.includeLogHint"));
                                });
                            });
                            dom.el(el("span.toggle-switch"), |dom| {
                                dom.empty(self.ui.el("input#bug-include-log[type=checkbox]").state(CHECKED, self.ui.checked("bug-include-log")));
                                dom.empty(el("span.toggle-switch__slider"));
                            });
                        }).clicked() {
                            self.toggle("bug-include-log");
                        }
                    });
                    dom.el(self.ui.el("p.error-message.hidden#bug-report-error"), |dom| {
                        self.fill("bug-report-error", dom);
                    });
                });
                dom.el(el("div.modal__actions"), |dom| {
                    if dom.button(self.ui.el("button.btn.btn--outline#btn-bug-cancel"), |dom| {
                        self.label("btn-bug-cancel", "settings.cancel", dom);
                    }).clicked() {
                        self.click("btn-bug-cancel");
                    }
                    if dom.button(self.ui.el("button.btn.btn--primary#btn-bug-open"), |dom| {
                        self.label("btn-bug-open", "bugReport.open", dom);
                    }).clicked() {
                        self.click("btn-bug-open");
                    }
                });
            });
        });
    }

    pub(crate) fn view_language_picker(&mut self, dom: &mut Dom<'_>) {
        dom.el(self.ui.el("div.modal.hidden#language-picker"), |dom| {
            if dom.button(el("div.modal__backdrop"), |dom| {
                let _ = &dom;
            }).clicked() {
                self.click("language-picker>modal__backdrop");
            }
            dom.hit(el("div.modal__content.language-picker-content"), egui::Sense::CLICK, |dom| {
                dom.el(el("div.modal__icon.modal__icon--accent"), |dom| {
                    dom.icon_with(el("svg"), icons::GLOBE_LANG, 2.0, true);
                });
                dom.el(self.ui.el("h3.modal__title#language-picker-title"), |dom| {
                    self.label("language-picker-title", "languagePicker.title", dom);
                });
                dom.el(el("p.modal__text"), |dom| {
                    dom.text(self.t("languagePicker.subtitle"));
                });
                dom.el(self.ui.el("div.language-cards#language-picker-cards"), |dom| {
                    self.fill("language-picker-cards", dom);
                });
            });
        });
    }

    pub(crate) fn view_welcome_modal(&mut self, dom: &mut Dom<'_>) {
        dom.el(self.ui.el("div.modal.hidden#welcome-modal"), |dom| {
            if dom.button(el("div.modal__backdrop"), |dom| {
                let _ = &dom;
            }).clicked() {
                self.click("welcome-modal>modal__backdrop");
            }
            dom.hit(el("div.modal__content.welcome-content"), egui::Sense::CLICK, |dom| {
                dom.el(el("div.modal__icon.modal__icon--accent"), |dom| {
                    dom.icon_with(el("svg"), icons::DOWNLOAD, 2.0, true);
                });
                dom.el(self.ui.el("h3.modal__title#welcome-title"), |dom| {
                    self.label("welcome-title", "welcome.title", dom);
                });
                dom.el(el("p.modal__text.welcome__lead"), |dom| {
                    dom.text(self.t("welcome.lead"));
                });
                dom.el(el("div.welcome__choices"), |dom| {
                    if dom.button(el("button.welcome__choice"), |dom| {
                        dom.el(el("span.welcome__choice-icon"), |dom| {
                            dom.icon_with(el("svg").size(20.0, 20.0), icons::FOLDER, 2.0, true);
                        });
                        dom.el(el("span.welcome__choice-text"), |dom| {
                            dom.el(el("span.welcome__choice-title"), |dom| {
                                dom.text(self.t("welcome.uploadTitle"));
                            });
                            dom.el(el("span.welcome__choice-hint"), |dom| {
                                dom.text(self.t("welcome.uploadHint"));
                            });
                        });
                    }).clicked() {
                        self.click("welcome__choice[data-choice=upload]");
                    }
                    if dom.button(el("button.welcome__choice"), |dom| {
                        dom.el(el("span.welcome__choice-icon"), |dom| {
                            dom.icon_with(el("svg").size(20.0, 20.0), icons::SEARCH, 2.0, true);
                        });
                        dom.el(el("span.welcome__choice-text"), |dom| {
                            dom.el(el("span.welcome__choice-title"), |dom| {
                                dom.text(self.t("welcome.searchTitle"));
                            });
                            dom.el(el("span.welcome__choice-hint"), |dom| {
                                dom.text(self.t("welcome.searchHint"));
                            });
                        });
                    }).clicked() {
                        self.click("welcome__choice[data-choice=search]");
                    }
                    if dom.button(el("button.welcome__choice"), |dom| {
                        dom.el(el("span.welcome__choice-icon"), |dom| {
                            dom.icon_with(el("svg").size(20.0, 20.0), icons::WRENCH, 2.0, true);
                        });
                        dom.el(el("span.welcome__choice-text"), |dom| {
                            dom.el(el("span.welcome__choice-title"), |dom| {
                                dom.text(self.t("welcome.patchTitle"));
                            });
                            dom.el(el("span.welcome__choice-hint"), |dom| {
                                dom.text(self.t("welcome.patchHint"));
                            });
                        });
                    }).clicked() {
                        self.click("welcome__choice[data-choice=patch]");
                    }
                });
                dom.el(el("div.welcome__location"), |dom| {
                    dom.el(el("span.welcome__location-label"), |dom| {
                        dom.text(self.t("welcome.location"));
                    });
                    dom.el(self.ui.el("code.welcome__location-path#welcome-location-path"), |dom| {
                        self.fill("welcome-location-path", dom);
                    });
                    if dom.button(self.ui.el("button.btn.btn--small.btn--outline#btn-welcome-location"), |dom| {
                        self.label("btn-welcome-location", "welcome.change", dom);
                    }).clicked() {
                        self.click("btn-welcome-location");
                    }
                });
                dom.el(el("div.welcome__footer"), |dom| {
                    if dom.button(el("a.link"), |dom| {
                        dom.text(self.t("welcome.docs"));
                    }).clicked() {
                        self.open_url("https://smd.mcbabel.de/documentation/");
                    }
                    if dom.button(self.ui.el("button.btn.btn--small#btn-welcome-close"), |dom| {
                        self.label("btn-welcome-close", "welcome.later", dom);
                    }).clicked() {
                        self.click("btn-welcome-close");
                    }
                });
            });
        });
    }
}
