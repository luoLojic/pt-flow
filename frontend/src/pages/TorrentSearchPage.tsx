import { useEffect, useMemo, useState } from 'react'
import { useMutation } from '@tanstack/react-query'
import { Alert, Button, Input, Select, Space, Table, Tag, Tooltip, Typography, message } from 'antd'
import { ChevronLeft, ChevronRight, Download, Search } from 'lucide-react'
import { ApiError, api, type EvaluatedTorrent } from '../api'
import { ConfigError, ConfigLoading, EmptyList, PageHeader } from '../components'
import { useConfig } from '../config-hooks'

const { Text } = Typography
const PAGE_SIZE = 50

function formatBytes(value: number | null) {
  if (value == null || !Number.isFinite(value) || value <= 0) return '未知'
  const units = ['B', 'KB', 'MB', 'GB', 'TB']
  let current = value
  let index = 0
  while (current >= 1024 && index < units.length - 1) {
    current /= 1024
    index += 1
  }
  return `${current.toFixed(index >= 3 ? 2 : 1)} ${units[index]}`
}

function formatTime(value: number | null, timezone: string) {
  if (value == null) return '未知'
  try {
    return new Date(value * 1000).toLocaleString('zh-CN', { hour12: false, timeZone: timezone })
  } catch {
    return new Date(value * 1000).toLocaleString('zh-CN', { hour12: false })
  }
}

export default function TorrentSearchPage() {
  const configQuery = useConfig()
  const [siteId, setSiteId] = useState('')
  const [ruleId, setRuleId] = useState<string>()
  const [keyword, setKeyword] = useState('')
  const [page, setPage] = useState(1)
  const [submittingId, setSubmittingId] = useState<string>()

  const config = configQuery.data?.config
  const enabledSites = useMemo(() => config?.sites.filter((site) => site.enabled) ?? [], [config])
  const rules = useMemo(
    () => config?.download_rules.filter((rule) => rule.enabled && rule.site_account_id === siteId) ?? [],
    [config, siteId],
  )

  useEffect(() => {
    if (!siteId && enabledSites[0]) setSiteId(enabledSites[0].id)
  }, [enabledSites, siteId])

  useEffect(() => {
    if (!rules.some((rule) => rule.id === ruleId)) setRuleId(rules[0]?.id)
  }, [ruleId, rules])

  const search = useMutation({
    mutationFn: ({ targetPage }: { targetPage: number }) => api.searchTorrents({
      site_id: siteId,
      rule_id: ruleId,
      keyword: keyword.trim() || undefined,
      page: targetPage,
      page_size: PAGE_SIZE,
    }),
    onSuccess: (result) => setPage(result.page),
  })

  const submit = useMutation({
    mutationFn: (torrent: EvaluatedTorrent) => api.submitTorrent(ruleId!, torrent.id),
    onMutate: (torrent) => setSubmittingId(torrent.id),
    onSuccess: (result) => {
      result.added ? message.success(result.message) : message.warning(result.message)
      search.mutate({ targetPage: page })
    },
    onError: (error: ApiError) => message.error(error.message),
    onSettled: () => setSubmittingId(undefined),
  })

  if (configQuery.isLoading) return <ConfigLoading />
  if (configQuery.isError || !config) return <ConfigError />

  const errorMessage = search.error instanceof ApiError ? search.error.message : search.error ? '检索失败' : undefined
  const result = search.data

  return (
    <>
      <PageHeader title="种子检索" description="查看站点返回的种子及其自动下载规则判定" />
      {enabledSites.length === 0 ? <Alert className="page-alert" type="info" showIcon message="请先添加并启用站点账号" /> : (
        <div className="search-toolbar">
          <Select aria-label="站点账号" value={siteId || undefined} placeholder="选择站点" options={enabledSites.map((site) => ({ value: site.id, label: site.name }))} onChange={(value) => { setSiteId(value); setPage(1); search.reset() }} />
          <Select aria-label="自动下载规则" value={ruleId} placeholder="选择规则" options={rules.map((rule) => ({ value: rule.id, label: rule.name }))} onChange={(value) => { setRuleId(value); setPage(1); search.reset() }} notFoundContent="该站点没有启用的规则" allowClear />
          <Input aria-label="检索关键词" value={keyword} placeholder="关键词（可留空）" allowClear onChange={(event) => setKeyword(event.target.value)} onPressEnter={() => search.mutate({ targetPage: 1 })} />
          <Button type="primary" icon={<Search size={16} />} loading={search.isPending} disabled={!siteId} onClick={() => search.mutate({ targetPage: 1 })}>检索</Button>
        </div>
      )}
      {errorMessage && <Alert className="page-alert" type="error" showIcon message="检索失败" description={errorMessage} />}
      {!result ? <EmptyList description="选择站点后开始检索" /> : result.torrents.length === 0 ? <EmptyList description="没有检索到种子" /> : (
        <>
          <Table<EvaluatedTorrent>
            className="torrent-table"
            rowKey="id"
            dataSource={result.torrents}
            pagination={false}
            scroll={{ x: 1120 }}
            columns={[
              { title: '种子', dataIndex: 'title', width: 350, render: (_, torrent) => <div className="torrent-title"><Text strong>{torrent.title}</Text>{torrent.subtitle && <Text type="secondary">{torrent.subtitle}</Text>}</div> },
              { title: '体积', dataIndex: 'size_bytes', width: 105, render: formatBytes },
              { title: '发布时间', dataIndex: 'published_at', width: 174, render: (value: number | null) => formatTime(value, config.system.timezone) },
              { title: '促销', dataIndex: 'promo', width: 100, render: (promo: EvaluatedTorrent['promo']) => promo === 'free' ? <Tag color="green">Free</Tag> : promo === 'two_x_free' ? <Tag color="cyan">2xFree</Tag> : <Tag>其他</Tag> },
              { title: '促销截止', dataIndex: 'promo_ends_at', width: 174, render: (value: number | null) => formatTime(value, config.system.timezone) },
              { title: 'H&R', dataIndex: 'hit_and_run', width: 72, render: (value: boolean | null) => value == null ? <Tag color="warning">未知</Tag> : value ? <Tag color="orange">是</Tag> : '否' },
              { title: '做种/下载', width: 100, render: (_, torrent) => `${torrent.seeders ?? '-'} / ${torrent.leechers ?? '-'}` },
              { title: '规则判定', width: 210, render: (_, torrent) => torrent.eligible ? <Tag color="success">符合</Tag> : <Tooltip title={torrent.rejection_reasons.join('；')}><Text type="secondary" ellipsis>{torrent.rejection_reasons[0]}</Text></Tooltip> },
              { title: '操作', fixed: 'right', width: 92, render: (_, torrent) => <Tooltip title={!ruleId ? '请先选择规则' : torrent.eligible ? '提交到规则绑定的下载器' : torrent.rejection_reasons.join('；')}><Button type="text" icon={<Download size={16} />} aria-label="提交下载" disabled={!ruleId || !torrent.eligible} loading={submit.isPending && submittingId === torrent.id} onClick={() => submit.mutate(torrent)} /></Tooltip> },
            ]}
          />
          <div className="search-pagination">
            <Text type="secondary">第 {result.page} 页{result.total != null ? `，共 ${result.total} 条` : ''}</Text>
            <Space>
              <Button icon={<ChevronLeft size={16} />} disabled={result.page <= 1 || search.isPending} onClick={() => search.mutate({ targetPage: result.page - 1 })}>上一页</Button>
              <Button icon={<ChevronRight size={16} />} disabled={!result.has_more || search.isPending} onClick={() => search.mutate({ targetPage: result.page + 1 })}>下一页</Button>
            </Space>
          </div>
        </>
      )}
    </>
  )
}
