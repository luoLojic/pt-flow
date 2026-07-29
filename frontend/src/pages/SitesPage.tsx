import { useState } from 'react'
import { Button, Form, Input, InputNumber, Modal, Popconfirm, Select, Switch, Table, Tag, Tooltip, message } from 'antd'
import { Pencil, PlugZap, Trash2 } from 'lucide-react'
import { useMutation } from '@tanstack/react-query'
import { ApiError, api, type SiteAccountConfig } from '../api'
import { AddButton, ConfigError, ConfigLoading, EmptyList, PageHeader } from '../components'
import { useConfig, useSaveConfig } from '../config-hooks'
import { createId } from '../config-utils'

type SiteForm = {
  name: string
  plugin_id: 'mteam' | 'carpt'
  base_url: string
  credential: string
  enabled: boolean
  max_pages: number
  request_interval_secs: number
}

const pluginLabels = { mteam: 'M-Team', carpt: 'CarPT' }

export default function SitesPage() {
  const query = useConfig()
  const save = useSaveConfig()
  const [form] = Form.useForm<SiteForm>()
  const [editing, setEditing] = useState<SiteAccountConfig | null>()
  const [testingId, setTestingId] = useState<string>()
  const testConnection = useMutation({
    mutationFn: api.testSite,
    onMutate: setTestingId,
    onSuccess: () => message.success('站点连接成功，凭据有效'),
    onError: (error: ApiError) => message.error(error.message),
    onSettled: () => setTestingId(undefined),
  })
  const pluginId = Form.useWatch('plugin_id', form) ?? 'mteam'

  if (query.isLoading) return <ConfigLoading />
  if (query.isError || !query.data) return <ConfigError />
  const current = query.data

  const openEditor = (site?: SiteAccountConfig) => {
    setEditing(site ?? null)
    const selectedPlugin = site?.plugin_id ?? 'mteam'
    const credentialKey = selectedPlugin === 'mteam' ? 'token' : 'cookie'
    form.setFieldsValue({
      name: site?.name ?? pluginLabels[selectedPlugin],
      plugin_id: selectedPlugin,
      base_url: site?.base_url ?? (selectedPlugin === 'mteam' ? 'https://api.m-team.cc' : 'https://carpt.net'),
      credential: site?.credentials[credentialKey] ?? '',
      enabled: site?.enabled ?? true,
      max_pages: site?.max_pages ?? 5,
      request_interval_secs: site?.request_interval_secs ?? 1,
    })
  }

  const closeEditor = () => {
    setEditing(undefined)
    form.resetFields()
  }

  const submit = (values: SiteForm) => {
    const id = editing?.id ?? createId('site')
    const credentialKey = values.plugin_id === 'mteam' ? 'token' : 'cookie'
    const site: SiteAccountConfig = {
      id,
      name: values.name.trim(),
      plugin_id: values.plugin_id,
      base_url: values.base_url.trim().replace(/\/$/, ''),
      enabled: values.enabled,
      credentials: { [credentialKey]: values.credential ?? '' },
      max_pages: values.max_pages,
      request_interval_secs: values.request_interval_secs,
    }
    const sites = editing ? current.config.sites.map((item) => item.id === id ? site : item) : [...current.config.sites, site]
    save.mutate({ current, config: { ...current.config, sites } }, { onSuccess: closeEditor })
  }

  const remove = (site: SiteAccountConfig) => {
    if (current.config.download_rules.some((rule) => rule.site_account_id === site.id)) {
      message.error('该站点仍被自动下载规则引用')
      return
    }
    save.mutate({ current, config: { ...current.config, sites: current.config.sites.filter((item) => item.id !== site.id) } })
  }

  return (
    <>
      <PageHeader title="站点账号" description="管理 M-Team API Token 和 CarPT Cookie" action={<AddButton label="添加站点" onClick={() => openEditor()} />} />
      {current.config.sites.length === 0 ? <EmptyList description="尚未添加站点账号" /> : (
        <Table rowKey="id" dataSource={current.config.sites} pagination={false} scroll={{ x: 760 }} columns={[
          { title: '名称', dataIndex: 'name', width: 170 },
          { title: '站点', dataIndex: 'plugin_id', width: 130, render: (value: 'mteam' | 'carpt') => pluginLabels[value] },
          { title: '地址', dataIndex: 'base_url', ellipsis: true },
          { title: '凭据', width: 100, render: (_, site) => <Tag color={current.saved_secrets.some((path) => path.startsWith(`/sites/${site.id}/credentials/`)) ? 'success' : 'default'}>{current.saved_secrets.some((path) => path.startsWith(`/sites/${site.id}/credentials/`)) ? '已保存' : '未填写'}</Tag> },
          { title: '状态', dataIndex: 'enabled', width: 90, render: (enabled: boolean) => <Tag color={enabled ? 'green' : 'default'}>{enabled ? '启用' : '停用'}</Tag> },
          { title: '操作', width: 132, fixed: 'right', render: (_, site) => <div className="row-actions">
            <Tooltip title="测试连接"><Button type="text" icon={<PlugZap size={16} />} aria-label="测试连接" loading={testConnection.isPending && testingId === site.id} onClick={() => testConnection.mutate(site.id)} /></Tooltip>
            <Tooltip title="编辑"><Button type="text" icon={<Pencil size={16} />} aria-label="编辑" onClick={() => openEditor(site)} /></Tooltip>
            <Popconfirm title="删除这个站点账号？" onConfirm={() => remove(site)}><Tooltip title="删除"><Button type="text" danger icon={<Trash2 size={16} />} aria-label="删除" /></Tooltip></Popconfirm>
          </div> },
        ]} />
      )}
      <Modal title={editing ? '编辑站点账号' : '添加站点账号'} open={editing !== undefined} onCancel={closeEditor} onOk={() => form.submit()} confirmLoading={save.isPending} destroyOnHidden>
        <Form form={form} layout="vertical" requiredMark={false} onFinish={submit}>
          <div className="form-grid">
            <Form.Item name="name" label="名称" rules={[{ required: true, whitespace: true }]}><Input /></Form.Item>
            <Form.Item name="plugin_id" label="站点" rules={[{ required: true }]}><Select options={[{ value: 'mteam', label: 'M-Team' }, { value: 'carpt', label: 'CarPT' }]} onChange={(value) => form.setFieldsValue({ base_url: value === 'mteam' ? 'https://api.m-team.cc' : 'https://carpt.net', credential: '' })} /></Form.Item>
          </div>
          <Form.Item name="base_url" label="站点地址" rules={[{ required: true }, { type: 'url' }]}><Input /></Form.Item>
          <Form.Item name="credential" label={pluginId === 'mteam' ? 'API Token' : 'Cookie'} rules={editing ? [] : [{ required: true }]}><Input.Password placeholder={editing && current.saved_secrets.some((path) => path.startsWith(`/sites/${editing.id}/credentials/`)) ? '已保存' : undefined} /></Form.Item>
          <div className="form-grid">
            <Form.Item name="max_pages" label="最大扫描页数" rules={[{ required: true }]}><InputNumber min={1} max={100} precision={0} className="full-input" /></Form.Item>
            <Form.Item name="request_interval_secs" label="请求间隔" rules={[{ required: true }]}><InputNumber min={0} max={3600} precision={0} addonAfter="秒" className="full-input" /></Form.Item>
          </div>
          <Form.Item name="enabled" label="启用账号" valuePropName="checked"><Switch /></Form.Item>
        </Form>
      </Modal>
    </>
  )
}
