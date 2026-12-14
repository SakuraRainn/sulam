import { withBase } from './paths';

export type Lang = 'en' | 'zh';
export type PageSlug =
  | 'index'
  | 'vision'
  | 'features'
  | 'conformance'
  | 'operators'
  | 'limits';

export interface WikiPageMeta {
  slug: PageSlug;
  group: 'start' | 'design' | 'reference';
  title: Record<Lang, string>;
  navLabel: Record<Lang, string>;
  summary: Record<Lang, string>;
}

export const GROUP_LABELS: Record<WikiPageMeta['group'], Record<Lang, string>> = {
  start: { en: 'Start', zh: '开始' },
  design: { en: 'How it works', zh: '机制' },
  reference: { en: 'Reference', zh: '参考' },
};

export const WIKI_PAGES: WikiPageMeta[] = [
  {
    slug: 'index',
    group: 'start',
    title: { en: 'Overview', zh: '概述' },
    navLabel: { en: 'Overview', zh: '概述' },
    summary: {
      en: 'What Sulam is, what its authors do and do not do',
      zh: 'Sulam 是什么，作者做什么、不做什么',
    },
  },
  {
    slug: 'vision',
    group: 'start',
    title: { en: 'Vision', zh: '愿景' },
    navLabel: { en: 'Vision', zh: '愿景' },
    summary: {
      en: 'From blind trust to checkable defaults, and stated uses',
      zh: '从盲目信任到可核验的默认设置，以及适用用途',
    },
  },
  {
    slug: 'features',
    group: 'design',
    title: { en: 'Unique features', zh: '核心特点' },
    navLabel: { en: 'Unique features', zh: '核心特点' },
    summary: {
      en: 'Escrow, 3-day refund, installments, public split, judges, and no-logs',
      zh: '托管、3 天退款、按月分期、公开分账、判官与不记日志',
    },
  },
  {
    slug: 'conformance',
    group: 'design',
    title: { en: 'Conformance levels', zh: '规范符合等级' },
    navLabel: { en: 'Conformance levels', zh: '规范符合等级' },
    summary: {
      en: 'On-chain checks, guild audits, hardware attestation, and deviations',
      zh: '链上核验、行会审核、硬件证明与偏离裁定',
    },
  },
  {
    slug: 'operators',
    group: 'reference',
    title: { en: 'Operator duties', zh: '运营者的责任' },
    navLabel: { en: 'Operator duties', zh: '运营者的责任' },
    summary: {
      en: 'Use policy, network defaults, data retention, sanctions, and abuse',
      zh: '使用政策、网络默认限制、数据保留、制裁筛查与滥用处理',
    },
  },
  {
    slug: 'limits',
    group: 'reference',
    title: { en: 'Limits and status', zh: '边界与现状' },
    navLabel: { en: 'Limits and status', zh: '边界与现状' },
    summary: {
      en: 'Draft stage, MVP scope, termination appeals, and what software cannot stop',
      zh: '草稿阶段、MVP 范围、停用申诉目标与软件的局限',
    },
  },
];

export function pageHref(lang: Lang, slug: PageSlug): string {
  const prefix = lang === 'en' ? '' : 'zh/';
  const tail = slug === 'index' ? '' : `${slug}/`;
  return withBase(`${prefix}${tail}`);
}

export function getPageMeta(slug: PageSlug): WikiPageMeta {
  const found = WIKI_PAGES.find((p) => p.slug === slug);
  if (!found) throw new Error(`Unknown wiki slug: ${slug}`);
  return found;
}

export function getPrevNext(slug: PageSlug): {
  prev: WikiPageMeta | null;
  next: WikiPageMeta | null;
} {
  const idx = WIKI_PAGES.findIndex((p) => p.slug === slug);
  return {
    prev: idx > 0 ? WIKI_PAGES[idx - 1] : null,
    next: idx >= 0 && idx < WIKI_PAGES.length - 1 ? WIKI_PAGES[idx + 1] : null,
  };
}

export function getSidebarGroups(lang: Lang) {
  const order: WikiPageMeta['group'][] = ['start', 'design', 'reference'];
  return order.map((group) => ({
    key: group,
    label: GROUP_LABELS[group][lang],
    items: WIKI_PAGES.filter((p) => p.group === group),
  }));
}
