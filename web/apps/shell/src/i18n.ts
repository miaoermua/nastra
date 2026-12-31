import i18n from "i18next";
import { initReactI18next } from "react-i18next";

// Keys owned by the shell. Module packages register nothing themselves; the
// shell bundles their translation keys so a failed module never blocks the
// first screen (docs/web.md).
const resources = {
  zh: {
    translation: {
      nav: {
        dashboard: "概览",
        services: "服务",
        logs: "日志",
        files: "文件",
        settings: "设置",
      },
      window: { close: "关闭" },
      desktop: {
        open: "打开",
        openEmbedded: "嵌入打开",
        openTab: "在新标签页打开",
        closeWindow: "关闭该窗口",
        hideIcon: "从桌面隐藏",
        refresh: "刷新模块列表",
        taskManager: "任务管理器",
      },
      taskbar: { minimize: "最小化", restore: "恢复", close: "关闭" },
      taskmanager: {
        title: "任务管理器",
        windows: "窗口",
        jobs: "任务",
        noWindows: "没有打开的窗口",
        noJobs: "没有任务",
        minimized: "已最小化",
        active: "当前",
        close: "关闭",
        placeholderNote: "任务列表为占位数据，等 Job 列表接口接入。",
      },
      widgets: {
        system: "系统信息",
        modules: "模块状态",
        loading: "加载中…",
        unavailable: "不可用",
        noModules: "没有模块",
      },
      dashboard: {
        title: "概览",
        loading: "加载中…",
        hostname: "主机名",
        distribution: "发行版",
        kernel: "内核",
        uptime: "运行时间",
        unavailable: "无法获取系统信息",
      },
      services: {
        title: "服务",
        loading: "加载中…",
        count: "{{count}} 个单元",
        enabled: "已启用",
        disabledLabel: "已禁用",
        col: { name: "名称", state: "状态", enabled: "启用", actions: "操作" },
        action: {
          start: "启动",
          stop: "停止",
          restart: "重启",
          enable: "启用",
          disable: "禁用",
        },
      },
      logs: {
        title: "日志",
        connected: "已连接",
        disconnected: "未连接",
        resume: "恢复滚动（{{count}} 行新日志）",
        filter: {
          unit: "单元过滤",
          kernel: "仅内核",
          severity: "级别",
          all: "全部级别",
          warningPlus: "warning 及以上",
          errPlus: "error 及以上",
          critPlus: "critical 及以上",
        },
      },
      files: { title: "文件", placeholder: "文件浏览尚未实现。允许目录由管理员在设置中配置。" },
      settings: { title: "设置", placeholder: "设置页面尚未实现。" },
    },
  },
  en: {
    translation: {
      nav: {
        dashboard: "Dashboard",
        services: "Services",
        logs: "Logs",
        files: "Files",
        settings: "Settings",
      },
      window: { close: "Close" },
      desktop: {
        open: "Open",
        openEmbedded: "Open embedded",
        openTab: "Open in new tab",
        closeWindow: "Close this window",
        hideIcon: "Hide from desktop",
        refresh: "Refresh module list",
        taskManager: "Task manager",
      },
      taskbar: { minimize: "Minimize", restore: "Restore", close: "Close" },
      taskmanager: {
        title: "Task manager",
        windows: "Windows",
        jobs: "Jobs",
        noWindows: "No open windows",
        noJobs: "No jobs",
        minimized: "minimized",
        active: "active",
        close: "Close",
        placeholderNote: "Job list is placeholder data until the jobs endpoint lands.",
      },
      widgets: {
        system: "System",
        modules: "Modules",
        loading: "Loading…",
        unavailable: "Unavailable",
        noModules: "No modules",
      },
      dashboard: {
        title: "Dashboard",
        loading: "Loading…",
        hostname: "Hostname",
        distribution: "Distribution",
        kernel: "Kernel",
        uptime: "Uptime",
        unavailable: "System info unavailable",
      },
      services: {
        title: "Services",
        loading: "Loading…",
        count: "{{count}} units",
        enabled: "enabled",
        disabledLabel: "disabled",
        col: { name: "Name", state: "State", enabled: "Enabled", actions: "Actions" },
        action: {
          start: "Start",
          stop: "Stop",
          restart: "Restart",
          enable: "Enable",
          disable: "Disable",
        },
      },
      logs: {
        title: "Logs",
        connected: "connected",
        disconnected: "disconnected",
        resume: "Resume ({{count}} new lines)",
        filter: {
          unit: "Filter by unit",
          kernel: "Kernel only",
          severity: "Severity",
          all: "All severities",
          warningPlus: "Warning+",
          errPlus: "Error+",
          critPlus: "Critical+",
        },
      },
      files: { title: "Files", placeholder: "File browsing is not implemented yet. Allowed directories are configured by the admin in Settings." },
      settings: { title: "Settings", placeholder: "Settings page is not implemented yet." },
    },
  },
} as const;

void i18n.use(initReactI18next).init({
  resources,
  lng: "zh",
  fallbackLng: "en",
  interpolation: { escapeValue: false },
});

export default i18n;