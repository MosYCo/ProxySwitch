import { useState, useCallback } from "react"
import type { Project, Environment } from "@/api"

export function useDialogs() {
  // 项目对话框
  const [projectDialogOpen, setProjectDialogOpen] = useState(false)
  const [editingProject, setEditingProject] = useState<Project | null>(null)

  // 环境对话框
  const [envDialogOpen, setEnvDialogOpen] = useState(false)
  const [editingEnvName, setEditingEnvName] = useState<string | null>(null)
  const [editingEnv, setEditingEnv] = useState<Environment | null>(null)
  const [duplicateSeed, setDuplicateSeed] = useState<{ source: string; environment: Environment; suggestedName: string } | null>(null)

  const openAddProject = useCallback(() => {
    setEditingProject(null)
    setProjectDialogOpen(true)
  }, [])

  const openEditProject = useCallback((project: Project) => {
    setEditingProject(project)
    setProjectDialogOpen(true)
  }, [])

  const openAddEnv = useCallback(() => {
    setEditingEnvName(null)
    setEditingEnv(null)
    setDuplicateSeed(null)
    setEnvDialogOpen(true)
  }, [])

  const openEditEnv = useCallback((envName: string, env: Environment) => {
    setEditingEnvName(envName)
    setEditingEnv(env)
    setDuplicateSeed(null)
    setEnvDialogOpen(true)
  }, [])

  const openDuplicateEnv = useCallback((source: string, env: Environment, suggestedName: string) => {
    setEditingEnvName(null)
    setEditingEnv(null)
    setDuplicateSeed({ source, environment: env, suggestedName })
    setEnvDialogOpen(true)
  }, [])

  return {
    projectDialogOpen,
    setProjectDialogOpen,
    editingProject,
    envDialogOpen,
    setEnvDialogOpen,
    editingEnvName,
    editingEnv,
    duplicateSeed,
    openAddProject,
    openEditProject,
    openAddEnv,
    openEditEnv,
    openDuplicateEnv,
  }
}
