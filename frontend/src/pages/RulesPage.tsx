import { useState } from 'react'
import { useMutation } from '@tanstack/react-query'
import { Alert, Button, Form, Input, InputNumber, Modal, Popconfirm, Select, Switch, Table, Tooltip, message } from 'antd'
import { Copy, Pencil, RefreshCw, Trash2 } from 'lucide-react'
import { ApiError, api, type DownloadRuleConfig } from '../api'
import { AddButton, ConfigError, ConfigLoading, EmptyList, PageHeader } from '../components'
import { useConfig, useSaveConfig } from '../config-hooks'
import { createId, DAY, fromOptionalScaled, GB, HOUR, MB, MINUTE, optionalScaled } from '../config-utils'

type RuleForm = {
  name: string; downloader_id: string; site_account_id: string; enabled: boolean; scan_interval_minutes: number
  max_publish_age_days: number; min_promo_remaining_hours: number; min_size_gb?: number; max_size_gb?: number
  exclude_hit_and_run: boolean; max_concurrent_downloads: number; save_path?: string
  upload_limit_mbps?: number; download_limit_mbps?: number
}

export default function RulesPage() {
  const query = useConfig()
  const save = useSaveConfig()
  const [form] = Form.useForm<RuleForm>()
  const [editing, setEditing] = useState<DownloadRuleConfig | null>()
  const [scanningId, setScanningId] = useState<string>()
  const scan = useMutation({
    mutationFn: api.scanRule,
    onMutate: setScanningId,
    onSuccess: (result) => result.skip_reason
      ? message.warning(`扫描未执行：${result.skip_reason}`)
      : message.success(`扫描完成：检索 ${result.inspected} 个，新增 ${result.added} 个，失败 ${result.failed} 个`),
    onError: (error: ApiError) => message.error(error.message),
    onSettled: () => setScanningId(undefined),
  })
  if (query.isLoading) return <ConfigLoading />
  if (query.isError || !query.data) return <ConfigError />
  const current = query.data
  const canAdd = current.config.sites.length > 0 && current.config.downloaders.length > 0

  const openEditor = (rule?: DownloadRuleConfig, copy = false) => {
    setEditing(copy ? null : rule ?? null)
    form.setFieldsValue({
      name: copy ? `${rule?.name ?? ''} 副本` : rule?.name ?? '自动下载规则', downloader_id: rule?.downloader_id ?? current.config.downloaders[0]?.id,
      site_account_id: rule?.site_account_id ?? current.config.sites[0]?.id, enabled: copy ? false : rule?.enabled ?? false,
      scan_interval_minutes: rule ? rule.scan_interval_secs / MINUTE : 3, max_publish_age_days: rule ? rule.max_publish_age_secs / DAY : 6,
      min_promo_remaining_hours: rule ? rule.min_promo_remaining_secs / HOUR : 24,
      min_size_gb: fromOptionalScaled(rule?.min_size_bytes, GB), max_size_gb: fromOptionalScaled(rule?.max_size_bytes, GB),
      exclude_hit_and_run: rule?.exclude_hit_and_run ?? true, max_concurrent_downloads: rule?.max_concurrent_downloads ?? 3,
      save_path: rule?.save_path ?? undefined, upload_limit_mbps: fromOptionalScaled(rule?.upload_limit_bytes_per_sec, MB), download_limit_mbps: fromOptionalScaled(rule?.download_limit_bytes_per_sec, MB),
    })
  }
  const closeEditor = () => { setEditing(undefined); form.resetFields() }
  const submit = (values: RuleForm) => {
    const id = editing?.id ?? createId('rule')
    const rule: DownloadRuleConfig = {
      id, name: values.name.trim(), downloader_id: values.downloader_id, site_account_id: values.site_account_id, enabled: values.enabled,
      scan_interval_secs: Math.round(values.scan_interval_minutes * MINUTE), max_publish_age_secs: Math.round(values.max_publish_age_days * DAY),
      min_promo_remaining_secs: Math.round(values.min_promo_remaining_hours * HOUR), min_size_bytes: optionalScaled(values.min_size_gb, GB), max_size_bytes: optionalScaled(values.max_size_gb, GB),
      exclude_hit_and_run: values.exclude_hit_and_run, max_concurrent_downloads: values.max_concurrent_downloads, save_path: values.save_path?.trim() || null,
      upload_limit_bytes_per_sec: optionalScaled(values.upload_limit_mbps, MB), download_limit_bytes_per_sec: optionalScaled(values.download_limit_mbps, MB),
    }
    const rules = editing ? current.config.download_rules.map((saved) => saved.id === id ? rule : saved) : [...current.config.download_rules, rule]
    save.mutate({ current, config: { ...current.config, download_rules: rules } }, { onSuccess: closeEditor })
  }
  const siteName = (id: string) => current.config.sites.find((site) => site.id === id)?.name ?? id
  const downloaderName = (id: string) => current.config.downloaders.find((item) => item.id === id)?.name ?? id

  return (
    <>
      <PageHeader title="自动下载" description="每条规则绑定一个站点账号和一个下载器" action={<AddButton label="创建规则" onClick={() => openEditor()} disabled={!canAdd} />} />
      {!canAdd && <Alert className="page-alert" type="info" showIcon message="创建规则前需要先添加站点账号和下载器" />}
      {canAdd && <Alert className="page-alert" type={current.config.system.auto_tasks_enabled ? 'warning' : 'info'} showIcon message={current.config.system.auto_tasks_enabled ? '自动任务总开关已开启' : '自动任务总开关已关闭'} description={current.config.system.auto_tasks_enabled ? '下方处于启用状态的规则会按扫描间隔自动运行，无需再点击启动。' : '规则不会被后台调度；“立即扫描”仍属于管理员手工操作。'} />}
      {current.config.download_rules.length === 0 ? <EmptyList description="尚未创建自动下载规则" /> : <Table rowKey="id" dataSource={current.config.download_rules} pagination={false} scroll={{ x: 860 }} columns={[
        { title: '规则名称', dataIndex: 'name', width: 190 }, { title: '站点账号', dataIndex: 'site_account_id', width: 160, render: siteName },
        { title: '下载器', dataIndex: 'downloader_id', width: 160, render: downloaderName }, { title: '扫描间隔', dataIndex: 'scan_interval_secs', width: 110, render: (value: number) => `${value / MINUTE} 分钟` },
        { title: '并发', dataIndex: 'max_concurrent_downloads', width: 80 }, { title: '自动运行', dataIndex: 'enabled', width: 100, render: (enabled: boolean, rule) => <Switch size="small" checked={enabled} loading={save.isPending} onChange={(checked) => save.mutate({ current, config: { ...current.config, download_rules: current.config.download_rules.map((saved) => saved.id === rule.id ? { ...saved, enabled: checked } : saved) } })} /> },
        { title: '操作', width: 174, fixed: 'right', render: (_, rule) => <div className="row-actions"><Tooltip title="立即扫描"><Button type="text" icon={<RefreshCw size={16} />} disabled={!rule.enabled} loading={scan.isPending && scanningId === rule.id} onClick={() => scan.mutate(rule.id)} /></Tooltip><Tooltip title="复制"><Button type="text" icon={<Copy size={16} />} onClick={() => openEditor(rule, true)} /></Tooltip><Tooltip title="编辑"><Button type="text" icon={<Pencil size={16} />} onClick={() => openEditor(rule)} /></Tooltip><Popconfirm title="删除这条规则？" onConfirm={() => save.mutate({ current, config: { ...current.config, download_rules: current.config.download_rules.filter((saved) => saved.id !== rule.id) } })}><Tooltip title="删除"><Button type="text" danger icon={<Trash2 size={16} />} /></Tooltip></Popconfirm></div> },
      ]} />}
      <Modal width={760} title={editing ? '编辑自动下载规则' : '创建自动下载规则'} open={editing !== undefined} onCancel={closeEditor} onOk={() => form.submit()} confirmLoading={save.isPending} destroyOnHidden>
        <Form form={form} layout="vertical" requiredMark={false} onFinish={submit}>
          <Form.Item name="name" label="规则名称" rules={[{ required: true, whitespace: true }]}><Input /></Form.Item>
          <div className="form-grid"><Form.Item name="site_account_id" label="站点账号" rules={[{ required: true }]}><Select options={current.config.sites.map((site) => ({ value: site.id, label: site.name }))} /></Form.Item><Form.Item name="downloader_id" label="下载器" rules={[{ required: true }]}><Select options={current.config.downloaders.map((item) => ({ value: item.id, label: item.name }))} /></Form.Item></div>
          <div className="form-grid-3"><Form.Item name="scan_interval_minutes" label="扫描间隔" rules={[{ required: true }]}><InputNumber min={1} precision={0} addonAfter="分钟" className="full-input" /></Form.Item><Form.Item name="max_publish_age_days" label="发布时间上限" rules={[{ required: true }]}><InputNumber min={0.01} precision={2} addonAfter="天" className="full-input" /></Form.Item><Form.Item name="min_promo_remaining_hours" label="最短免费剩余" rules={[{ required: true }]}><InputNumber min={0} precision={1} addonAfter="小时" className="full-input" /></Form.Item></div>
          <div className="form-grid"><Form.Item name="min_size_gb" label="最小体积"><InputNumber min={0} precision={2} addonAfter="GB" className="full-input" /></Form.Item><Form.Item name="max_size_gb" label="最大体积"><InputNumber min={0} precision={2} addonAfter="GB" className="full-input" /></Form.Item></div>
          <div className="form-grid"><Form.Item name="max_concurrent_downloads" label="最大同时下载数" rules={[{ required: true }]}><InputNumber min={1} precision={0} className="full-input" /></Form.Item><Form.Item name="save_path" label="保存路径"><Input placeholder="继承下载器默认路径" /></Form.Item></div>
          <div className="form-grid"><Form.Item name="upload_limit_mbps" label="单种上传限速"><InputNumber min={0} precision={2} addonAfter="MB/s" className="full-input" /></Form.Item><Form.Item name="download_limit_mbps" label="单种下载限速"><InputNumber min={0} precision={2} addonAfter="MB/s" className="full-input" /></Form.Item></div>
          <div className="switch-row"><Form.Item name="exclude_hit_and_run" label="排除 H&R" valuePropName="checked"><Switch /></Form.Item><Form.Item name="enabled" label="启用规则" valuePropName="checked"><Switch /></Form.Item></div>
        </Form>
      </Modal>
    </>
  )
}
